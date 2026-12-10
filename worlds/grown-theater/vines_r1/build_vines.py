#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Build one vine-audition world: the R3 cave's wall section + one variety + its baked glow on the rock.

  uv run build_vines.py --rock theater_r3_cave.glb --variety v1 --out OUT_DIR [--seed N]

--rock is the R3 cave glb (regenerable with build_theater_r3.py; kept out of git). Writes OUT_DIR/<variety>.glb (+ .focus.json, .stats.json)."""
import argparse, importlib, json, sys, time
from pathlib import Path
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import vinelib as vl
import common
from world import write_world

VARIETIES = {"v1": "v1_venation", "v2": "v2_frills", "v3": "v3_turing", "v4": "v4_fronds", "v4b": "v4b_fronds", "v3b": "v3b_lichen", "v5": "v5_combined"}
# pass 2: a real corner of the room (left wall running into the ceiling, seen from a seat); the whole cave is rendered, only this region is built on
REGION = (-5.4, -0.8, 0.3, 5.3, -5.0, 1.6)
PASS2 = ("v4b", "v3b", "v5")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rock", required=True)
    ap.add_argument("--variety", required=True, choices=list(VARIETIES))
    ap.add_argument("--out", required=True)
    ap.add_argument("--seed", type=int, default=11)
    ap.add_argument("--res", type=int, default=2048)
    ap.add_argument("--gain", type=float, default=1.0)
    ap.add_argument("--peak", type=float, default=0.55)
    ap.add_argument("--no-bake", action="store_true")
    a = ap.parse_args()
    t0 = time.time()
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    rock = vl.load_rock(a.rock)
    p2 = a.variety in PASS2
    sec = vl.cut_section(rock, REGION) if p2 else vl.cut_section(rock)
    surf = vl.Surface(sec, vl.img(rock["tex"]["orm"]), spacing=0.016 if p2 else 0.012)
    print(f"section {len(sec['idx'])} tris, {surf.area:.1f} m2, {len(surf.pos)} samples ({time.time()-t0:.1f}s)")
    mod = importlib.import_module(VARIETIES[a.variety])
    r = mod.build(surf, seed=a.seed, **({"rock": rock, "sec": sec} if a.variety == "v3" else ({"rock": rock, "sec": sec, "region": common.seat_visible(surf, cone_deg=36, dmax=7.0)} if a.variety in ("v3b", "v5") else ({"region": common.seat_visible(surf)} if p2 else {}))))
    if p2:
        r["focus"] = common.seat_focus(surf, r, np.random.default_rng(a.seed))
    parts = r["part"] if isinstance(r["part"], list) else [r["part"]]
    print(f"{a.variety}: {r['stats']} ({time.time()-t0:.1f}s)")
    if a.no_bake:
        emis = np.zeros((a.res, a.res, 3), np.float32)
    else:
        e, mask = vl.bake_light(sec, r["emit"], tex={k: vl.img(rock["tex"][k]) for k in ("alb", "nrm", "orm")}, res=a.res)
        emis = vl.tonemap_bake(e, mask, peak=a.peak, gain=a.gain)
        print(f"bake: {len(r['emit'][0])} emitters, max {e.max():.3f}, mean(masked) {e[mask].mean():.4f} ({time.time()-t0:.1f}s)")
    info = write_world(out / f"{a.variety}.glb", rock, sec, emis, parts, r["focus"], name=a.variety, render=rock if p2 else None, grey=p2)
    info.update(r["stats"]); info["seconds"] = round(time.time() - t0, 1); info["emitters"] = int(len(r["emit"][0]))
    (out / f"{a.variety}.stats.json").write_text(json.dumps(info, indent=1))
    print(info)


if __name__ == "__main__":
    main()
