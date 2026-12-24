#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""CPU diagnostic for the r3 shell: mesh one region of the field with marching cubes at a given voxel size and draw it flat-shaded
(mesh normals only, no textures) from a seat, with a numpy z-buffer rasteriser. Used to tell grid stair-steps from bake artefacts
without a GPU.

  uv run region_raster.py --out OUT [--workers N]
"""
from __future__ import annotations

import argparse
import os
import sys
from multiprocessing import Pool
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw
from skimage.measure import marching_cubes

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build_rock_r3 as b  # noqa: E402
from build_theater_r2 import taubin_smooth  # noqa: E402
import rock_bake as rb  # noqa: E402

# ceiling and wall left of the screen, seen from the front seat looking up-left (where S and the coordinator saw the stair-steps)
LO = np.array([-5.6, 2.2, -6.6], np.float32)
HI = np.array([-0.6, 6.0, -2.0], np.float32)
CAM = np.array([0.0, 1.15, 0.0], np.float32)
TGT = np.array([-2.6, 4.0, -4.6], np.float32)
FOV = 38.0
W, H = 960, 640
_F = None


def _slab(args):
    xs, ys, zs = args
    X, Y, Z = np.meshgrid(xs, ys, zs, indexing="ij")
    return _F.eval(np.stack([X.ravel(), Y.ravel(), Z.ravel()], 1)).reshape(len(xs), len(ys), len(zs))


def mesh(field, h, taubin, workers):
    global _F
    _F = field
    xs, ys, zs = (np.arange(LO[k], HI[k] + h, h, dtype=np.float32) for k in range(3))
    sl = max(2, len(zs) // (workers * 4))
    with Pool(workers) as pool:
        vol = np.concatenate(pool.map(_slab, [(xs, ys, zs[z0:z0 + sl]) for z0 in range(0, len(zs), sl)]), axis=2)
    V, F, _, _ = marching_cubes(vol, 0.0, spacing=(h, h, h))
    V = (V + LO[None]).astype(np.float32)
    V, F = rb.weld_and_clean(V, F.astype(np.int32))
    if taubin:
        V = taubin_smooth(V, F, iters=taubin, lam=0.33, mu=-0.35)
    return V, F


def raster(V, F, label):
    fwd = TGT - CAM
    fwd /= np.linalg.norm(fwd)
    right = np.cross(fwd, [0, 1, 0]); right /= np.linalg.norm(right)
    up = np.cross(right, fwd)
    rel = V - CAM
    x, y, z = rel @ right, rel @ up, rel @ fwd
    f = 0.5 * H / np.tan(np.radians(FOV) / 2)
    sx = W / 2 + f * x / np.maximum(z, 1e-3)
    sy = H / 2 - f * y / np.maximum(z, 1e-3)
    tri = V[F]
    n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    n /= np.maximum(np.linalg.norm(n, axis=1, keepdims=True), 1e-12)
    view = -(tri.mean(1) - CAM)
    view /= np.linalg.norm(view, axis=1, keepdims=True)
    n *= np.sign(np.sum(n * view, 1, keepdims=True))
    L = np.array([0.35, -0.25, 0.9], np.float32); L /= np.linalg.norm(L)   # roughly from the screen toward the seats
    shade = 0.10 + 0.85 * np.clip(n @ (-L if False else L), 0, 1) ** 1.0
    zb = np.full((H, W), np.inf, np.float32)
    img = np.zeros((H, W), np.float32)
    keep = (z[F].min(1) > 0.2)
    for t in np.nonzero(keep)[0]:
        i0, i1, i2 = F[t]
        xa, ya = np.array([sx[i0], sx[i1], sx[i2]]), np.array([sy[i0], sy[i1], sy[i2]])
        x0, x1 = max(int(np.floor(xa.min())), 0), min(int(np.ceil(xa.max())), W - 1)
        y0, y1 = max(int(np.floor(ya.min())), 0), min(int(np.ceil(ya.max())), H - 1)
        if x0 > x1 or y0 > y1:
            continue
        gx, gy = np.meshgrid(np.arange(x0, x1 + 1) + 0.5, np.arange(y0, y1 + 1) + 0.5)
        d = (ya[1] - ya[2]) * (xa[0] - xa[2]) + (xa[2] - xa[1]) * (ya[0] - ya[2])
        if abs(d) < 1e-9:
            continue
        l0 = ((ya[1] - ya[2]) * (gx - xa[2]) + (xa[2] - xa[1]) * (gy - ya[2])) / d
        l1 = ((ya[2] - ya[0]) * (gx - xa[2]) + (xa[0] - xa[2]) * (gy - ya[2])) / d
        l2 = 1 - l0 - l1
        m = (l0 >= 0) & (l1 >= 0) & (l2 >= 0)
        if not m.any():
            continue
        zz = l0 * z[i0] + l1 * z[i1] + l2 * z[i2]
        sub = zb[y0:y1 + 1, x0:x1 + 1]
        w = m & (zz < sub)
        sub[w] = zz[w]
        img[y0:y1 + 1, x0:x1 + 1][w] = shade[t]
    im = Image.fromarray((np.clip(img, 0, 1) ** (1 / 2.2) * 255).astype(np.uint8)).convert("RGB")
    ImageDraw.Draw(im).text((6, 4), label, fill=(255, 255, 140))
    return im


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--workers", type=int, default=int(os.environ.get("CC_JOB_CPU", "4")))
    a = ap.parse_args()
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    cases = [("r3s field, 2.5 cm voxels (as built)", False, False, 0.025, 1),
             ("r3s field, 1.25 cm voxels", False, False, 0.0125, 1),
             ("union field, narrow grooves, 2.5 cm voxels", True, False, 0.025, 1),
             ("r3t: union field, wide grooves, 2.5 cm voxels", True, True, 0.025, 1)]
    for k, (label, union, wide, h, tb) in enumerate(cases):
        V, F = mesh(b.StrataShell("b", union=union, wide_grooves=wide), h, tb, a.workers)
        im = raster(V, F, f"{label}: {len(F)} tris")
        im.save(out / f"region-{k}.png")
        print(label, len(F), flush=True)


if __name__ == "__main__":
    main()
