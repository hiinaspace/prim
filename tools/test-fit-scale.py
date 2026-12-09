#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Device scaling oracle (Fit round 3): no headset, no window, no daemon, no audio, no session bus.

  tools/test-fit-scale.py [--fault control|scale-live-head|scale-off|loco-unscaled|fit-offset-unscaled|fit-height-unsaved|fit-height-noclamp|measure-norange|measure-nosteady|measure-shortwindow|measure-untracked|measure-longframe|measure-desktop|fit-load-fallback|set-body-prescaled|k-clamp-narrow|near-floor|scale-every-frame|mirror-no-refit|pointer-cutoff-unscaled|arm-fit-noclamp|arm-fit-noop|arm-fit-bone-scale|measure-from-camera|measure-drive|extra-identity|k-floor-old|scale-key-narrow|emit-each|refit-no-emit] [--godot BIN] [--bundle DIR] [--out DIR]

Runs client/avatar/scale_test.gd under `godot --headless` with `--scale-report FILE` (see that file's header for the cases), then
checks the report's numbers again from outside, restated here in plain Python: the world scale is the avatar's eye height over the
person's saved height, the seated and the standing start give the same scale, the 1.2 m and 1.9 m avatars get 0.706 and 1.118 for a
1.7 m person, a 5 cm wrist nudge is 5 x k cm, a full stick walks 1.6 x k m/s, the arm scale is within 0.9 to 1.1, and the peers' body
datagram is still 248 bytes (its code file is pinned in test-fit.py).

With no --fault it runs the control (must pass) and every fault (each must fail): red before green.
Same scratch HOME and output rules as test-fit.py: --out must be absent or an empty directory of yours.
"""
import argparse, json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAULTS = ["scale-live-head", "scale-off", "loco-unscaled", "fit-offset-unscaled", "fit-height-unsaved", "fit-height-noclamp",
          "measure-norange", "measure-nosteady", "measure-shortwindow", "measure-untracked", "measure-longframe", "measure-desktop",
          "fit-load-fallback", "set-body-prescaled", "k-clamp-narrow", "near-floor", "scale-every-frame", "mirror-no-refit",
          "pointer-cutoff-unscaled", "arm-fit-noclamp", "arm-fit-noop", "arm-fit-bone-scale",
          "measure-from-camera", "measure-drive", "extra-identity", "k-floor-old", "scale-key-narrow", "emit-each", "refit-no-emit"]
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["control"] + FAULTS)
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
a = ap.parse_args()
sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with, scratch_env  # noqa: E402

OUT = fresh_out(a.out, "prim-fit-scale-")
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


def near(x, y, tol):
    return abs(x - y) <= tol


def run(fault):
    label = fault or "control"
    d = OUT / label
    d.mkdir()
    rpt = d / "scale.report.json"
    cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--fixed-fps", "60", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/scale_test.gd", "--", "--scale-report", str(rpt)]
    env = scratch_env(os.environ, d)
    env["PRIM_FAULT"] = fault
    p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=900, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)
    (d / "godot.log").write_text(p.stdout + p.stderr)
    if not rpt.exists():
        print(f"[{label}] FAIL no report (rc={p.returncode}); see {d}/godot.log")
        return None, ["no report"]
    r = json.loads(rpt.read_text())
    bad = [f"godot: {c['name']}  {json.dumps(c['detail'])[:160]}" for c in r["checks"] if not c["pass"]]
    # the same numbers, from outside
    u = r.get("untouched", {})
    if u and not near(u["k"], max(0.05 / 2.2, min(10.0, u["avatar_eye"] / 1.6)), 0.001):
        bad.append(f"untouched: k {u['k']} is not avatar eye {u['avatar_eye']} over 1.6")
    s = r.get("seated", {})
    if s and not (near(s["k_seated"], s["want"], 0.002) and near(s["k_standing"], s["want"], 0.002)):
        bad.append(f"seated/standing: {s}")
    for tgt, v in r.get("sizes", {}).items():
        if not near(v["k"], v["avatar_eye"] / 1.7, 0.002):
            bad.append(f"size {tgt}: k {v['k']} is not {v['avatar_eye']}/1.7")
        if not near(v["avatar_eye"], float(tgt), 0.03):
            bad.append(f"size {tgt}: the avatar is {v['avatar_eye']} m")
    o = r.get("offset")
    if o and not near(o["moved_cm"], 5.0 * o["k"], 0.15):
        bad.append(f"offset: moved {o['moved_cm']} cm for 5 cm at k {o['k']}")
    l = r.get("loco")
    if l and not near(l["speed"], l["want"], 0.1 * l["want"]):
        bad.append(f"loco: {l}")
    for name, v in r.get("arms", {}).items():
        sc = v["on"]["scale"]
        if not (0.9 - 5e-4 <= sc <= 1.1 + 5e-4):
            bad.append(f"arms {name}: scale {sc} outside 0.9 to 1.1")
    for name, v in r.get("bends", {}).items():
        if v["miss_m"] > 0.02 or abs(v["drawn"][0] - v["solver"][0]) > 0.002 or abs(v["drawn"][1] - v["solver"][1]) > 0.002:
            bad.append(f"bends {name}: {v}")
    if r.get("bends") is not None and len(r["bends"]) != 6:
        bad.append(f"bends: {len(r['bends'])} cases, want 6")
    for name, v in r.get("limits", {}).items():
        near_want = max(0.001, min(1.0, 0.05 * v["k"]))
        if abs(v["near"] - near_want) > 0.001:
            bad.append(f"limits {name}: near {v['near']} for k {v['k']}")
    for name, v in r.get("roll", {}).items():
        if v["miss_m"] > 0.02 or abs(v["drawn"][0] - v["solver"][0]) > 0.002 or abs(v["drawn"][1] - v["solver"][1]) > 0.002:
            bad.append(f"roll {name}: {v}")
    if r.get("roll") is not None and len(r["roll"]) != 18:
        bad.append(f"roll: {len(r['roll'])} cases, want 18 (2 arms x 3 scales x 3 bends)")
    fl = r.get("floor")
    if fl and (fl["k"] >= 0.05 or not near(fl["speed"], fl["want"], 0.1 * fl["want"])):
        bad.append(f"floor: {fl}")
    if r.get("emits") is not None and r["emits"]["swap"] != 1:
        bad.append(f"emits: {r['emits']}")
    if not (r.get("lifecycle") and r.get("idle") and r.get("mirror") and r.get("pointer") and r.get("roll") and r.get("floor") and r.get("emits")):
        bad.append("report lacks lifecycle/idle/mirror/pointer/roll/floor/emits")
    pr = r.get("peers", {})
    if pr and pr["size"] != 248:
        bad.append(f"peers: {pr}")
    if r.get("persist") is None:
        bad.append("report lacks persist")
    print(f"[{label}] {len(r['checks'])} godot checks, {len(bad)} failed")
    for b in bad[:12]:
        print("   FAIL " + b)
    return r, bad


rc = 0
if a.fault:
    r, bad = run("" if a.fault == "control" else a.fault)
    sys.exit(2 if r is None else (1 if bad else 0))
for label, want_pass in [("", True)] + [(f, False) for f in FAULTS]:
    r, bad = run(label)
    ok = r is not None and ((not bad) == want_pass)
    print(("OK   " if ok else "WRONG ") + f"{label or 'control'}: expected {'pass' if want_pass else 'fail'}")
    rc |= 0 if ok else 1
sys.exit(rc)
