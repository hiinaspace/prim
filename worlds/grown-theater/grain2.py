#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "pillow"]
# ///
"""Grain research, offline candidates only (no glb). Two tiling tile sets (1024 px = 0.8 m) and a comparison image.

  P  self-affine fracture surface (fBm height, Hurst 0.8, stretched along the strike) + cleavage-facet planes per cell (mixed sizes, three
     discrete orientations clustered in space) + chipped cell borders. Normal map + roughness + albedo. (Brown & Scholz-type fracture roughness,
     Ma et al. discrete-element-style packing of cells of mixed size, and Paris et al.'s smooth block bevels used as small chips.)
  R  crystal look by roughness / colour / specular tint, nearly flat normals: flat cells of mixed size, each with its own roughness (sharply
     different), a slight albedo tint, a few metallic flakes (tinted specular), and 1-4 degrees of per-cell tilt.

Conventions: tile image x = +u, image rows go down; slopes are stored as (dh/dx, dh/dy_up).
  uv run grain2.py --out OUT
"""
import argparse, sys
from pathlib import Path
import numpy as np
from scipy import ndimage
from scipy.spatial import cKDTree

sys.path.insert(0, str(Path(__file__).resolve().parent))
import detail5 as d5

N = 1024
TILE_M = 0.8


def grid(n=N):
    g = (np.arange(n) + 0.5) / n
    return np.meshgrid(g, g)  # x, y in tile units, y down


def pvoronoi(n, count, aspect, angle_deg, seed, jitter=0.9):
    """Periodic Voronoi with cells stretched by `aspect` along a direction. Returns cell id, d1, d2 (tile units, in unstretched space), and cell centres."""
    rng = np.random.default_rng(seed)
    m = int(round(np.sqrt(count)))
    gx, gy = np.meshgrid((np.arange(m) + 0.5) / m, (np.arange(m) + 0.5) / m)
    pts = np.stack([gx.ravel(), gy.ravel()], 1) + (rng.random((m * m, 2)) - 0.5) * jitter / m
    a = np.radians(angle_deg)
    R = np.array([[np.cos(a), np.sin(a)], [-np.sin(a), np.cos(a)]])  # rotate into the cell frame
    S = np.array([1.0 / aspect, 1.0])
    allp = np.concatenate([pts + [i, j] for i in (-1, 0, 1) for j in (-1, 0, 1)])
    ids = np.tile(np.arange(len(pts)), 9)
    tree = cKDTree((allp @ R.T) * S)
    X, Y = grid(n)
    q = np.stack([X.ravel(), Y.ravel()], 1)
    d, ix = tree.query((q @ R.T) * S, k=2)
    cell = ids[ix[:, 0]].reshape(n, n)
    ctr = allp[ix[:, 0]]
    return cell, d[:, 0].reshape(n, n) / S[1], d[:, 1].reshape(n, n) / S[1], pts, ctr.reshape(n, n, 2)


def fbm(n, H, seed, aniso=1.0, kmin=2, kmax=None):
    """Periodic self-affine surface: amplitude spectrum ~ k^-(1+H) (power ~ k^-(2+2H)), stretched along x by `aniso`. Zero mean, unit std."""
    rng = np.random.default_rng(seed)
    kx = np.fft.fftfreq(n, 1.0 / n)[None, :] / aniso
    ky = np.fft.fftfreq(n, 1.0 / n)[:, None]
    k = np.hypot(kx, ky)
    amp = np.where(k >= kmin, np.maximum(k, 1e-9) ** (-(1 + H)), 0.0)
    if kmax:
        amp *= np.exp(-(k / kmax) ** 4)
    f = np.fft.ifft2(amp * np.exp(2j * np.pi * rng.random((n, n)))).real
    return (f - f.mean()) / f.std()


def clustered_labels(npts, pts, seed, ncl=9, p_exc=0.2):
    rng = np.random.default_rng(seed)
    cp = rng.random((ncl * ncl, 2)); lab_c = rng.integers(0, 3, len(cp))
    allc = np.concatenate([cp + [i, j] for i in (-1, 0, 1) for j in (-1, 0, 1)]); ids = np.tile(np.arange(len(cp)), 9)
    _, ix = cKDTree(allc).query(pts)
    lab = lab_c[ids[ix]]
    exc = rng.random(npts) < p_exc
    return np.where(exc, rng.integers(0, 3, npts), lab)


def slopes_from_height(h, scale):
    gy, gx = np.gradient(h)  # rows down, cols right
    return gx * scale, -gy * scale  # dh/dx, dh/dy_up (per tile unit * scale)


def tile_P(seed=41):
    n = N
    m = lambda cm: cm / 100.0 / TILE_M
    dirs = np.array([[np.cos(np.radians(a)), np.sin(np.radians(a))] for a in (10.0, 70.0, 130.0)])
    # cells, mixed sizes: large laths (5 x 2.6 cm) and a fine packing, chosen per large cell
    cellA, a1, a2, ptsA, ctrA = pvoronoi(n, int(1 / (m(5.0) * m(2.6))), 2.0, 0, seed)
    cellB, b1, b2, ptsB, ctrB = pvoronoi(n, int(1 / (m(1.4) * m(0.9))), 1.6, 0, seed + 1)
    rng = np.random.default_rng(seed + 2)
    fine_cell = rng.random(len(ptsA)) < 0.55
    use_fine = fine_cell[cellA]
    labA = clustered_labels(len(ptsA), ptsA, seed + 3); labB = clustered_labels(len(ptsB), ptsB, seed + 4)
    tiltA = np.tan(np.radians(rng.uniform(3, 7, len(ptsA))))[:, None] * dirs[labA]
    tiltB = np.tan(np.radians(rng.uniform(2, 6, len(ptsB))))[:, None] * dirs[labB]
    sx = np.where(use_fine, tiltB[cellB, 0], tiltA[cellA, 0]); sy = np.where(use_fine, tiltB[cellB, 1], tiltA[cellA, 1])
    d1 = np.where(use_fine, b1, a1); d2 = np.where(use_fine, b2, a2)
    # a few twin laths: reverse the tilt on half of the large cells
    twin = (rng.random(len(ptsA)) < 0.35)[cellA] & ~use_fine
    sx = np.where(twin, -sx, sx); sy = np.where(twin, -sy, sy)
    # self-affine roughness on top: H = 0.8, stretched along the strike, rms slope 0.07
    h = fbm(n, 0.8, seed + 5, aniso=2.5, kmin=3)
    fx, fy = slopes_from_height(h, 1.0)
    rms = np.sqrt((fx ** 2 + fy ** 2).mean())
    fx, fy = fx / rms * 0.11, fy / rms * 0.11
    # chipped borders: a narrow outward-leaning bevel where two cells meet (Worley F2-F1)
    e = (d2 - d1) / 2
    chip = np.exp(-(e / m(0.12)) ** 2)
    cx_, cy_ = np.gradient(-e)
    cn = np.hypot(cx_, cy_) + 1e-9
    sx = sx + 0.25 * chip * cx_ / cn; sy = sy + 0.25 * chip * (-cy_) / cn
    sx, sy = sx + fx, sy + fy
    # albedo: cell tone, feldspar-light laths, sparse mafic specks, slightly darker in chips
    tone = np.where(use_fine, rng.uniform(0.62, 0.9, len(ptsB))[cellB], rng.uniform(0.84, 1.0, len(ptsA))[cellA])
    mafic = np.where(use_fine, (rng.random(len(ptsB)) < 0.12)[cellB], False)
    tone = np.where(mafic, 0.38, tone) * (1 - 0.2 * chip) * (1 + 0.06 * fbm(n, 0.8, seed + 6, kmin=8))
    rough = np.clip(0.62 + 0.10 * fbm(n, 0.8, seed + 7, kmin=4) - 0.12 * (~use_fine) + 0.12 * chip, 0.3, 0.95)
    alb = np.stack([tone * 1.0, tone * 0.98, tone * 0.95], 2).clip(0.05, 1)
    return dict(sx=sx, sy=sy, albedo=alb, rough=rough, metal=np.zeros((n, n)), name="P")


def tile_R(seed=61):
    n = N
    m = lambda cm: cm / 100.0 / TILE_M
    dirs = np.array([[np.cos(np.radians(a)), np.sin(np.radians(a))] for a in (10.0, 70.0, 130.0)])
    cellA, a1, a2, ptsA, _ = pvoronoi(n, int(1 / (m(3.6) * m(1.8))), 2.0, 0, seed)
    cellB, b1, b2, ptsB, _ = pvoronoi(n, int(1 / (m(1.1) * m(0.7))), 1.6, 0, seed + 1)
    rng = np.random.default_rng(seed + 2)
    fine = (rng.random(len(ptsA)) < 0.5)[cellA]
    # per-cell roughness from a few sharply different classes: polished (0.10), satin (0.22), semi (0.4), matte (0.7), dull (0.9)
    classes = np.array([0.10, 0.22, 0.40, 0.70, 0.90]); wts = np.array([0.18, 0.18, 0.2, 0.24, 0.2])
    rA = classes[rng.choice(5, len(ptsA), p=wts)]; rB = classes[rng.choice(5, len(ptsB), p=wts)]
    rough = np.where(fine, rB[cellB], rA[cellA])
    labA = clustered_labels(len(ptsA), ptsA, seed + 3); labB = clustered_labels(len(ptsB), ptsB, seed + 4)
    tA = np.tan(np.radians(rng.uniform(1.0, 4.0, len(ptsA))))[:, None] * dirs[labA]
    tB = np.tan(np.radians(rng.uniform(1.0, 4.0, len(ptsB))))[:, None] * dirs[labB]
    sx = np.where(fine, tB[cellB, 0], tA[cellA, 0]); sy = np.where(fine, tB[cellB, 1], tA[cellA, 1])
    # colour: grey-pink feldspar, smoky quartz, dark mafics; slight per-cell tint
    base = np.where(fine, rng.uniform(0.35, 0.8, len(ptsB))[cellB], rng.uniform(0.65, 0.95, len(ptsA))[cellA])
    tintA = rng.uniform(-0.05, 0.07, len(ptsA)); tintB = rng.uniform(-0.05, 0.05, len(ptsB))
    tint = np.where(fine, tintB[cellB], tintA[cellA])
    alb = np.stack([base * (1 + tint), base * 0.99, base * (1 - tint)], 2).clip(0.04, 1)
    # metallic flakes (mica-like): 14% of the fine cells, tinted specular, polished
    flake = fine & (np.where(fine, (rng.random(len(ptsB)) < 0.14)[cellB], False))
    metal = np.where(flake, 0.55, 0.0)
    rough = np.where(flake, 0.16, rough)
    alb = np.where(flake[..., None], np.array([0.55, 0.5, 0.42])[None, None] * base[..., None] * 1.4, alb).clip(0.04, 1)
    ang = np.radians(rng.uniform(0, 360, len(ptsB)))[cellB]
    ft = np.tan(np.radians(rng.uniform(12, 28, len(ptsB))))[cellB]
    sx = np.where(flake, ft * np.cos(ang), sx); sy = np.where(flake, ft * np.sin(ang), sy)
    e = (np.where(fine, b2 - b1, a2 - a1)) / 2
    alb = alb * (1 - 0.45 * np.exp(-(e / m(0.10)) ** 2))[..., None]  # dark hairline borders
    return dict(sx=sx, sy=sy, albedo=alb, rough=rough, metal=metal, name="R")


def tile_ref():
    t = d5.steep_tile(N, TILE_M)
    nrm = t["normal"].astype(np.float64) / 255 * 2 - 1
    sx = -nrm[..., 0] / np.maximum(nrm[..., 2], 0.2); sy = -nrm[..., 1] / np.maximum(nrm[..., 2], 0.2)
    return dict(sx=sx, sy=sy, albedo=np.repeat(t["albedo"][..., :3].astype(np.float64)[..., :3] / 255, 1, 2) * 0.82, rough=np.full((N, N), 0.8), metal=np.zeros((N, N)), name="it5")


# ---- shading ---------------------------------------------------------------------------------------------------------------------------
def ggx(n_h, a):
    a2 = a * a
    d = n_h * n_h * (a2 - 1) + 1
    return a2 / (np.pi * d * d + 1e-9)


def shade_point(t, crop, ppm, view_h=0.5, light=(0.50, 0.28, 0.42), E=1.2):
    """Theater-like: one small bright warm light, GGX specular + Lambert, nearly black ambient. Light and eye at distances from the crop centre in metres."""
    y0, x0, h, w = crop
    ys, xs = np.mgrid[y0:y0 + h, x0:x0 + w]
    zoom = ppm / (N / TILE_M)
    # sample the tile (repeated) by bilinear lookup in tile pixels
    ty = (ys / zoom) % N; tx = (xs / zoom) % N
    def samp(a, order=1):
        if a.ndim == 3:
            return np.stack([ndimage.map_coordinates(a[..., c], [ty, tx], order=order, mode="grid-wrap") for c in range(3)], 2)
        return ndimage.map_coordinates(a, [ty, tx], order=order, mode="grid-wrap")
    sx, sy = samp(t["sx"]), samp(t["sy"])
    alb, rough, metal = samp(t["albedo"]), samp(t["rough"]), samp(t["metal"])
    px = (xs - (x0 + w / 2)) / ppm; py = -(ys - (y0 + h / 2)) / ppm  # metres, y up
    pos = np.stack([px, py, np.zeros_like(px)], 2)
    nn = np.stack([-sx, -sy, np.ones_like(sx)], 2); nn /= np.linalg.norm(nn, axis=2, keepdims=True)
    Lp = np.array(light); Ep = np.array([0.0, -0.05, view_h])
    l = Lp - pos; dist = np.linalg.norm(l, axis=2, keepdims=True); l /= dist
    v = Ep - pos; v /= np.linalg.norm(v, axis=2, keepdims=True)
    hv = l + v; hv /= np.linalg.norm(hv, axis=2, keepdims=True)
    nl = np.clip((nn * l).sum(2), 0, 1); nv = np.clip((nn * v).sum(2), 1e-3, 1); nh = np.clip((nn * hv).sum(2), 0, 1); vh = np.clip((v * hv).sum(2), 0, 1)
    a = np.clip(rough, 0.05, 1) ** 2
    F0 = 0.04 * (1 - metal[..., None]) + alb * metal[..., None]
    F = F0 + (1 - F0) * ((1 - vh) ** 5)[..., None]
    k = (a + 1) ** 2 / 8
    G = (nl / (nl * (1 - k) + k)) * (nv / (nv * (1 - k) + k))
    spec = (ggx(nh, a) * G / (4 * nl * nv + 1e-3))[..., None] * F
    diff = alb * (1 - metal[..., None]) / np.pi
    warm = np.array([1.0, 0.82, 0.55])
    att = (E / (dist ** 2))[...]
    col = (diff + spec) * (nl * att[..., 0])[..., None] * warm + 0.004 * alb
    return col


def shade_graze(t, crop, ppm, light=(0.92, 0.10, 0.34)):
    y0, x0, h, w = crop
    ys, xs = np.mgrid[y0:y0 + h, x0:x0 + w]
    zoom = ppm / (N / TILE_M)
    ty = (ys / zoom) % N; tx = (xs / zoom) % N
    samp = lambda a: ndimage.map_coordinates(a, [ty, tx], order=1, mode="grid-wrap")
    sx, sy = samp(t["sx"]), samp(t["sy"])
    alb = np.stack([samp(t["albedo"][..., c]) for c in range(3)], 2)
    nn = np.stack([-sx, -sy, np.ones_like(sx)], 2); nn /= np.linalg.norm(nn, axis=2, keepdims=True)
    l = np.array(light) / np.linalg.norm(light)
    s = np.clip((nn * l).sum(2), 0, 1)
    return (0.06 + 0.94 * s)[..., None] * alb * 1.5


def tonemap(c):
    return (np.clip(c, 0, 1) ** (1 / 2.2) * 255 + 0.5).astype(np.uint8)


def make_sheet(tiles, out):
    from PIL import Image, ImageDraw
    PW, PH = 480, 270
    ppm_half, ppm_two = 1830.0, 1830.0 / 4
    sheet = Image.new("RGB", (3 * PW + 16, len(tiles) * (PH + 18) + 4), (18, 18, 22)); d = ImageDraw.Draw(sheet)
    labels = {"it5": "iteration 5 steep tile (reference)", "P": "P: self-affine fracture surface + cleavage facets + chipped borders",
              "R": "R: crystals by roughness / colour / tint, flat normals"}
    for r, t in enumerate(tiles):
        y = 2 + r * (PH + 18)
        d.text((4, y), f"{labels[t['name']]}   |  grazing 0.5 m   |  grazing 2 m   |  theater light (small warm light, GGX), 0.5 m", fill=(235, 235, 235))
        a = tonemap(shade_graze(t, (60, 60, PH, PW), ppm_half))
        # 2 m view: render at 458 px/m directly (the tile is 366 px), area-average by supersampling 4x then reducing
        big = shade_graze(t, (0, 0, PH * 4, PW * 4), ppm_two * 4)
        b = tonemap(big.reshape(PH, 4, PW, 4, 3).mean((1, 3)))
        c = tonemap(shade_point(t, (60, 60, PH, PW), ppm_half))
        for i, im in enumerate((a, b, c)):
            sheet.paste(Image.fromarray(im), (4 + i * (PW + 4), y + 14))
    sheet.save(out / "grain-compare-2.png")
    import os
    for q in (84, 78, 72, 66, 60, 54):
        sheet.save(out / "grain-compare-2.jpg", quality=q, optimize=True)
        if os.path.getsize(out / "grain-compare-2.jpg") <= 300 * 1024:
            break
    print("sheet", sheet.size, q, os.path.getsize(out / "grain-compare-2.jpg"))


def main():
    ap = argparse.ArgumentParser(); ap.add_argument("--out", default="out"); a = ap.parse_args()
    out = Path(a.out); out.mkdir(exist_ok=True, parents=True)
    tiles = [tile_ref(), tile_P(), tile_R()]
    make_sheet(tiles, out)
    for t in tiles[1:]:
        s = np.hypot(t["sx"], t["sy"])
        print(t["name"], "slope rms", float(np.sqrt((s ** 2).mean())), "max tilt deg", float(np.degrees(np.arctan(s.max()))), "rough mean", float(t["rough"].mean()))


if __name__ == "__main__":
    main()
