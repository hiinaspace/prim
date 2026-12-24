# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "pillow", "trimesh", "embreex", "scikit-image", "fast-simplification", "networkx", "rtree", "xatlas"]
# ///
"""build.py --rock F.glb --out DIR c1 c2 ... : one patched glb plus params json per concept."""
import argparse, importlib, json, time
from pathlib import Path
from common import Glb, surface

NAMES = dict(c1="c1_varves", c2="c2_agate", c3="c3_stereom", c4="c4_ribs", c5="c5_shelves", c6="c6_scutes", c7="c7_filmagate")
ap = argparse.ArgumentParser()
ap.add_argument("--rock", required=True); ap.add_argument("--out", required=True); ap.add_argument("concepts", nargs="+")
a = ap.parse_args()
out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
(out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
a.cache = str(out / "surface2048.npz")
for c in a.concepts:
    t = time.time()
    g = Glb(a.rock)
    p = importlib.import_module(NAMES[c]).build(g, a)
    g.write(out / f"{c}.glb")
    (out / f"{c}.json").write_text(json.dumps(p, indent=1))
    print(c, f"{time.time() - t:.0f}s", flush=True)
