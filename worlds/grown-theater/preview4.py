#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "pillow"]
# ///
"""Numpy preview of the iteration-4 detail tiles: shaded normal, albedo multiplier and a 2x2 repeat (seam check) -> OUT/detail-preview.png"""
import sys, time
from pathlib import Path
import numpy as np
from PIL import Image
sys.path.insert(0, str(Path(__file__).resolve().parent))
import detail4 as d4

out = Path(sys.argv[1] if len(sys.argv) > 1 else "out4"); out.mkdir(exist_ok=True, parents=True)
t = time.time()
r = d4.rock_tile(); print("rock", {k: v for k, v in r.items() if k not in ("normal", "albedo")}, f"{time.time() - t:.1f}s")
f = d4.floor_tile(); print("floor", {k: v for k, v in f.items() if k not in ("normal", "albedo")})

def panel(tile, shade_light=(0.55, 0.45, 0.7)):
    s = d4.shade(tile["normal"], shade_light)
    a = tile["albedo"].astype(float) / 255
    lit = (0.1 + s[..., None] * 0.9) * a
    return (np.clip(lit, 0, 1) ** (1 / 2.2) * 255).astype(np.uint8)
rp, fp = panel(r), panel(f)
rep = np.tile(rp[::2, ::2], (2, 2, 1))
sheet = np.zeros((1024 + 4, 2580, 3), np.uint8)
sheet[:1024, :1024] = rp
sheet[:512, 1028:1540] = rep[:512, :512]; sheet[512:1024, 1028:1540] = rep[512:, :512]  # repeat (half res) top-left of 2x2
sheet[:1024, 1544:2056] = np.concatenate([np.asarray(Image.fromarray(r["normal"]).resize((512, 512))), np.asarray(Image.fromarray(fp).resize((512, 512)))], 0)
sheet[:512, 2060:2572] = np.asarray(Image.fromarray(f["normal"]).resize((512, 512)))
sheet[512:1024, 2060:2572] = np.asarray(Image.fromarray(r["albedo"]).resize((512, 512)))
Image.fromarray(sheet).save(out / "detail-preview.png")
Image.fromarray(rp[:512, :512]).save(out / "rock-crop100.png")
Image.fromarray(fp[:512, :512]).save(out / "floor-crop100.png")
