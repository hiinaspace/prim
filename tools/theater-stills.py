#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Judging stills of a theater world through the real client, driven by a real film frame (client/world/tests/world_stills5.gd).

  tools/theater-stills.py --world /abs/F.glb --frame /abs/film.png --out DIR [--energy 1.0] [--measure-only] [--bundle DIR] [--client DIR] [--godot BIN]

Wraps tools/grown-stills.py (private headless compositor, one `prim session`; nothing on anyone's desktop). On the GPU host run it
under the GPU lock:   ~/org/tools/sayu-run --small --wait -- tools/theater-stills.py ...
Writes DIR/{seat,back,rock,floor,pair-off,pair-on}.png (1280x720) and DIR/measure.json (mean linear luminance of rock and floor views with
the screen light at energy 0 and at its set energy, --energy scales the world's own energy). The film frame is an input; none is committed.
"""
import argparse, os, subprocess, sys
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("--world", required=True)
ap.add_argument("--frame", required=True)
ap.add_argument("--out", required=True)
ap.add_argument("--energy", default="1.0")
ap.add_argument("--measure-only", action="store_true")
ap.add_argument("--assert-light", action="store_true", help="fail unless the screen light visibly lights the side-wall rock and nothing glows with it off")
ap.add_argument("--bundle")
ap.add_argument("--client")
ap.add_argument("--godot")
a = ap.parse_args()
env = dict(os.environ, PRIM_STILLS_FRAME=str(Path(a.frame).resolve()), PRIM_STILLS_ENERGY=a.energy)
if a.measure_only:
    env["PRIM_STILLS_ONLY"] = "measure"
cmd = [str(Path(__file__).with_name("grown-stills.py")), "--mode", "worldstills5", "--world", a.world, "--out", a.out]
for k in ("bundle", "client", "godot"):
    if getattr(a, k):
        cmd += [f"--{k}", getattr(a, k)]
rc = subprocess.run(cmd, env=env).returncode
if a.assert_light and rc == 0:
    import json
    m = json.loads((Path(a.out) / "measure.json").read_text())
    bad = []
    for v in ("rock-near", "rock-mid", "rock-far"):
        r = m[v]
        # the film's light is the only light: with it off the rock is near black (nothing glows), with it on the rock is clearly lit
        if r["off"] > 0.003:
            bad.append(f"{v}: light off still shows {r['off']:.4f} (something glows or ambient is too high; limit 0.003)")
        if r["delta"] < 0.015:
            bad.append(f"{v}: light adds only {r['delta']:.4f} (needs 0.015)")
        if r["ratio"] < 10.0:
            bad.append(f"{v}: on/off ratio {r['ratio']:.1f} (needs 10)")
    print("ASSERT-LIGHT " + ("FAIL" if bad else "PASS"))
    for b in bad:
        print("  " + b)
    rc = 1 if bad else 0
sys.exit(rc)
