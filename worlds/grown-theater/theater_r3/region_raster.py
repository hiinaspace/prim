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


VIEWS = {
    # ceiling and wall left of the screen from the front seat looking up-left (the r3s stair-steps)
    "upleft": ([-5.6, 2.2, -6.6], [-0.6, 6.0, -2.0], [0.0, 1.15, 0.0], [-2.6, 4.0, -4.6], 38.0),
    # the left wall from the closeL camera, upper-left part of that frame (the r3t dimples)
    "closeL": ([-6.8, 1.0, -0.5], [-3.2, 4.8, 4.5], [-2.0, 1.15, 1.5], [-4.6, 2.3, 1.6], 50.0),
}


def set_view(name):
    global LO, HI, CAM, TGT, FOV
    LO, HI, CAM, TGT, FOV = (np.array(x, np.float32) if isinstance(x, list) else x for x in VIEWS[name])


def diag_colours(field, V, F, mode):
    """Per-triangle colour from the union field's diagnostics at the triangle centre: mode "overlap" = how many blocks are within
    1 cm of the winning block (1 grey, 2 blue, 3+ red); mode "term" = what defines the surface there (facet
    plane green, box face red, chamfer blue, curved host because the depth clamp is active yellow)."""
    C = V[F].mean(1)
    field.diag = True
    out = np.zeros((len(C), 3), np.float32)
    for a in range(0, len(C), 200000):
        P = C[a:a + 200000]
        field.eval(P)
        d, bi = field.union_diag, field.diag_band
        o = np.tile(np.array([[0.85, 0.85, 0.85]], np.float32), (len(P), 1))
        if mode == "overlap":
            near = d["n_near"]
            o[bi] = np.where(near[:, None] >= 3, [1.0, 0.25, 0.2], np.where(near[:, None] == 2, [0.3, 0.5, 1.0], [0.85, 0.85, 0.85]))
        else:
            pal = np.array([[0.35, 0.9, 0.35], [1.0, 0.3, 0.25], [0.35, 0.55, 1.0]], np.float32)
            o[bi] = pal[d["term"]]
            o[field.last_clamped] = [1.0, 0.9, 0.2]
        out[a:a + len(P)] = o
    field.diag = False
    return out


def raster(V, F, label, rgb=None):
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
    img = np.zeros((H, W, 3), np.float32)
    col = shade[:, None] * (np.ones((1, 3), np.float32) if rgb is None else rgb)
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
        img[y0:y1 + 1, x0:x1 + 1][w] = col[t]
    im = Image.fromarray((np.clip(img, 0, 1) ** (1 / 2.2) * 255).astype(np.uint8))
    ImageDraw.Draw(im).text((6, 4), label, fill=(255, 255, 140))
    return im


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--workers", type=int, default=int(os.environ.get("CC_JOB_CPU", "4")))
    ap.add_argument("--view", default="upleft", choices=sorted(VIEWS))
    ap.add_argument("--cases", default="r3s,r3s-fine,r3t,r3t-hard")
    ap.add_argument("--diag", action="store_true", help="also draw the overlap and active-term maps for union cases")
    a = ap.parse_args()
    set_view(a.view)
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    allc = {"r3s": ("r3s field, 2.5 cm voxels (as built)", dict(), 0.025),
            "r3s-fine": ("r3s field, 1.25 cm voxels", dict(), 0.0125),
            "r3t": ("r3t: union, smooth min 0.8 cm / max 1.5 cm, 2.5 cm voxels", dict(union=True), 0.025),
            "r3t-calm": ("r3t-c: union, calm box faces, 2.5 cm voxels", dict(union=True, calm_faces=True), 0.025),
            "r3t-hard": ("r3t-h: union, hard min/max, chamfers only, 2.5 cm voxels", dict(union=True, hard=True), 0.025)}
    for name in a.cases.split(","):
        label, kw, h = allc[name]
        field = b.StrataShell("b", **kw)
        V, F = mesh(field, h, 1, a.workers)
        raster(V, F, f"{label}: {len(F)} tris").save(out / f"{a.view}-{name}.png")
        if a.diag and kw.get("union"):
            for mode in ("overlap", "term"):
                raster(V, F, f"{name} {mode}", diag_colours(field, V, F, mode)).save(out / f"{a.view}-{name}-{mode}.png")
        print(name, len(F), flush=True)


if __name__ == "__main__":
    main()
