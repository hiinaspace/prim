#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Pins Prim's shipped Fit start values for the Steam Frame controller to the VRChat probe recording (2026-12-16).

  tools/test-fit-vrc-defaults.py

Fixture: tools/data/vrc-probe-2026-12-16.json (the 24 [PRIMPROBE] records, the fields used here). No Godot needed: the constant table
in client/avatar/wrist_fit.gd is read as text and compared with what the fixture says.

Checks, each restated from the measurements and not from the code under test:
  frame-free   in "arms forward palms down" the left hand is left of the right hand, both are forward of the head, and VRChat's avatar
               wrist sits above and behind the tracked hand point in the head-yaw frame (no controller frame convention involved)
  scaling      the wrist offset in the tracked frame is exactly proportional to the avatar eye height (eye-height multiplier sweep), and
               the tracked head height scales with the multiplier too: the tracked space is scaled by avatar size, as Prim's k does
  table        along/out in PROFILE_SOURCE_NUDGE_CM["frame"]["grip"] = what the fixture gives for a 171 cm person against Prim's own 6 cm
  untouched    Index, Touch and generic keep zero start values (no measurement of them)
"""
import json, re, statistics as st, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
fx = json.loads((ROOT / "tools/data/vrc-probe-2026-12-16.json").read_text())["rows"]
src = (ROOT / "client/avatar/wrist_fit.gd").read_text()
REF_EYE_CM = 171.0    # the person the table is in (S's saved eye height); real cm = measured world cm per avatar metre x this height in m
PRIM_BACK_CM = 6.0    # Body.wrist_of: the wrist sits this far back along the fingers of the grip frame
fails = []


def check(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else "  " + str(detail)))
    if not ok:
        fails.append(name)


def arms_forward(clean_only=True):
    return [r for r in fx if r["label"].startswith("arms forward") and r["mul"] > 0 and (not clean_only or all(h["hand_off_sd"] < 0.003 for h in r["hands"].values()))]


# ---- frame-free sanity ----
for r in arms_forward(False):
    L, R = r["hands"]["L"]["trk_in_head_yaw"], r["hands"]["R"]["trk_in_head_yaw"]
    check(f"frame-free: mul {r['mul']}: left hand left of right hand, both forward of head", L[0] < R[0] and L[2] > 0 and R[2] > 0, (L, R))
up, back = [], []
for r in arms_forward():
    for s, h in r["hands"].items():
        w = [b - t for b, t in zip(h["bone_in_head_yaw"], h["trk_in_head_yaw"])]
        up.append(w[1] / r["eye_h"] * 100)
        back.append(-w[2] / r["eye_h"] * 100)
check("frame-free: the avatar wrist is above the tracked hand point in every clean arms-forward record", min(up) > 1.0, min(up))
check("frame-free: and behind it", min(back) > 1.5, min(back))
up_cm_m, back_cm_m = st.mean(up), st.mean(back)
print(f"     wrist above the tracked point {up_cm_m:.2f} cm and behind {back_cm_m:.2f} cm per metre of avatar eye height (n={len(up)})")

# ---- scaling ----
rigid = [(r["eye_h"], h["hand_off"]) for r in fx for h in r["hands"].values() if h["hand_off_sd"] < 0.0001]
per_m = [[abs(c) / e for c in o] for e, o in rigid]
spread = max(max(p[i] for p in per_m) - min(p[i] for p in per_m) for i in range(3))
check(f"scaling: the wrist offset per metre of avatar eye height is constant across the 0.5..2.0 sweep (n={len(rigid)})", spread < 0.005 and len({round(e, 2) for e, _ in rigid}) >= 5, spread)
ratios = {}
for r in fx:
    if r["label"].startswith("arms forward") and r["mul"] > 0:
        ratios.setdefault(r["mul"], []).append(r["head_in_origin"][1] / r["eye_h"])
hs = [st.mean(v) for v in ratios.values()]
check("scaling: tracked head height / avatar eye height is the same at 0.5, 0.8, 1.0, 1.25 and 2.0 (tracked space scaled by avatar size)", len(hs) >= 5 and max(hs) - min(hs) < 0.05, ratios)

# ---- table ----
real_up = up_cm_m * REF_EYE_CM / 100
real_back = back_cm_m * REF_EYE_CM / 100
want_out = round(-real_up * 2) / 2          # to the slider's 0.5 cm step
want_along = round((PRIM_BACK_CM - real_back) * 4) / 4
m = re.search(r'"frame":\s*\{"grip":\s*\{"roll":\s*([-\d.]+),\s*"along":\s*([-\d.]+),\s*"across":\s*([-\d.]+),\s*"out":\s*([-\d.]+)\}\}', src)
check("table: PROFILE_SOURCE_NUDGE_CM has a frame/grip entry", bool(m))
if m:
    roll, along, across, out = map(float, m.groups())
    check(f"table: out {out} = -{real_up:.2f} cm (above the grip point, to 0.5 cm)", abs(out - want_out) <= 0.01 and abs(out + real_up) <= 0.3, (out, want_out))
    check(f"table: along {along} = {PRIM_BACK_CM} - {real_back:.2f} cm back", abs(along - want_along) <= 0.01 and abs(PRIM_BACK_CM - along - real_back) <= 0.3, (along, want_along))
    check("table: across and roll are not set (sideways component not mirror-symmetric in the record; roll unmeasurable without the controller frame)", across == 0.0 and roll == 0.0)
check('table: the frame profile path maps to the "frame" family', '"/interaction_profiles/valve/frame_controller_valve": "frame"' in src)
for fam in ("index", "touch", "generic"):
    line = next((l for l in src[src.index("const PROFILE_SOURCE_NUDGE_CM"):].splitlines() if l.strip().startswith('"%s":' % fam)), None)
    check(f"untouched: {fam} has a start-value row and no grip entry in it", line is not None and '"grip"' not in line, line)
print("FAILED: " + ", ".join(fails) if fails else "all passed")
sys.exit(1 if fails else 0)
