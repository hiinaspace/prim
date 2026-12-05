"""Iteration 5 rock micro-detail: a granite/porphyry-like grain model tied to the chamber's joint geometry.

What a petrographic surface looks like, and what the tile does about it:
- a fine groundmass of anisotropic grains (aspect ~2.5 along u, the bedding strike, for the steep-face tile; nearly equant for the bedding-face tile),
  with a spread of sizes, plus sparse large laths (phenocrysts, aspect 2, about 3 x 1.5 cm) that fill ~15% of the area;
- cleavage facets: every grain and phenocryst gets one of THREE discrete orientations (the joint sets' own tilts, not random directions); the
  orientation is spatially clustered (clusters about 6 cm) so neighbouring crystals glint together, with ~20% individual exceptions;
- phenocrysts carry a twin (half the lath tilts the opposite way) and fine twinning striae; cell borders are thin grooves of unequal depth.
The albedo output is a MULTIPLIER (feldspar-light phenocrysts, dark mafic specks, a sparse thin-film hue on a few phenocrysts).
Conventions as detail4: red = n.T (T = +u), green = n.B (B = image-up), blue = n.N; the tile wraps in both directions.
"""
import numpy as np
from scipy import ndimage
import detail4 as d4


def _cell_values(cell, vals):
    return vals[cell]


def granite_tile(n=1024, size_m=0.8, seed=11, grain_cm=(0.70, 0.28), pheno_cm=(3.2, 1.6), pheno_frac=0.15, cleave_deg=(6.0, 12.0),
                 angles_deg=(0.0, 60.0, 120.0), film_frac=0.06, striae=True, ground_deg=None, groove_scale=1.0):
    ground_deg = cleave_deg if ground_deg is None else ground_deg
    rng = np.random.default_rng(seed)
    X, Y = d4.pix_grid(n)
    m = lambda cm: cm / 100.0 / size_m
    dirs = np.array([[np.cos(np.radians(a)), np.sin(np.radians(a))] for a in angles_deg])
    # spatial clusters that choose the discrete orientation
    ccell, _, _, _, cpts = d4.voronoi(n, 13, 13, seed + 7, jitter=0.9)
    clabel = rng.integers(0, 3, len(cpts))

    def orient_for(cell, npts):
        # label of the cluster under each cell's first pixel
        first = np.zeros(npts, int)
        flat = cell.reshape(-1)
        idx = np.unique(flat, return_index=True)
        first[idx[0]] = idx[1]
        lab = clabel[ccell.reshape(-1)[first]]
        rnd = rng.random(npts) < 0.20
        lab = np.where(rnd, rng.integers(0, 3, npts), lab)
        return lab

    sx = np.zeros((n, n)); sy = np.zeros((n, n))
    tone = np.ones((n, n)); col = np.ones((n, n, 3))
    # ---- groundmass: anisotropic fine grains with a size spread (two superposed populations, the finer one wins where it is nearer a border)
    cell, d1, d2, tc, pts = d4.voronoi(n, int(round(1 / m(grain_cm[0]))), int(round(1 / m(grain_cm[1]))), seed + 1, jitter=0.95)
    lab = orient_for(cell, len(pts))
    mag = np.radians(rng.uniform(*ground_deg, len(pts)))
    jit = rng.normal(0, np.radians(1.2), (len(pts), 2))
    tv = np.tan(mag)[:, None] * dirs[lab] + jit
    sx += tv[cell, 0]; sy += tv[cell, 1]
    e = (d2 - d1) / 2
    gw = m(0.18)
    ctr = tc / np.maximum(np.linalg.norm(tc, axis=2, keepdims=True), 1e-9)
    gdepth = rng.uniform(0.25, 0.8, len(pts))[cell]
    gs = d4.groove(e, gw, 0.5 * gw * 2.2) * gdepth * groove_scale
    sx += gs * ctr[..., 0]; sy += gs * ctr[..., 1]
    # a coarser grain population in patches (grain size varies across the rock)
    patch = ndimage.gaussian_filter(np.clip((d4.smooth_periodic(n, 0.2, 0.5, seed + 3) - 0.2) * 2.0, 0, 1), 2)
    cell_b, b1, b2, tcb, ptsb = d4.voronoi(n, int(round(1 / m(grain_cm[0] * 2.0))), int(round(1 / m(grain_cm[1] * 2.2))), seed + 4, jitter=0.95)
    labb = orient_for(cell_b, len(ptsb))
    magb = np.radians(rng.uniform(cleave_deg[0] + 1, cleave_deg[1] + 2, len(ptsb)))
    tvb = np.tan(magb)[:, None] * dirs[labb] + rng.normal(0, np.radians(1.2), (len(ptsb), 2))
    eb = (b2 - b1) / 2
    ctrb = tcb / np.maximum(np.linalg.norm(tcb, axis=2, keepdims=True), 1e-9)
    gsb = d4.groove(eb, gw * 1.3, 0.5 * gw * 1.5)
    sx = sx * (1 - patch) + patch * (tvb[cell_b, 0] + gsb * ctrb[..., 0])
    sy = sy * (1 - patch) + patch * (tvb[cell_b, 1] + gsb * ctrb[..., 1])
    # tone: grain-wise lightness, dark mafic specks
    gt = rng.uniform(0.78, 1.0, len(pts))
    mafic = rng.random(len(pts)) < 0.10
    gt = np.where(mafic, rng.uniform(0.45, 0.62, len(pts)), gt)
    tone *= gt[cell] * (1 - 0.35 * np.clip(1 - e / m(0.10), 0, 1))
    # ---- phenocrysts: sparse large laths
    cellp, p1, p2, tcp, ptsp = d4.voronoi(n, int(round(1 / m(pheno_cm[0]))), int(round(1 / m(pheno_cm[1]))), seed + 5, jitter=0.55)
    isp = rng.random(len(ptsp)) < pheno_frac
    labp = orient_for(cellp, len(ptsp))
    magp = np.radians(rng.uniform(cleave_deg[1], cleave_deg[1] + 5.0, len(ptsp)))
    tvp = np.tan(magp)[:, None] * dirs[labp]
    ep = (p2 - p1) / 2
    inside = isp[cellp] & (ep > m(0.16))  # leave a thin rim of groundmass around each lath
    twin_dir = np.array([np.cos(np.radians(25)), np.sin(np.radians(25))])
    twin = np.sign((tcp * twin_dir).sum(-1)) * 1.0
    spx = tvp[cellp, 0] * twin
    spy = tvp[cellp, 1] * twin
    if striae:
        ph = rng.uniform(0, 2 * np.pi, len(ptsp))[cellp]
        spy = spy + 0.045 * np.sin(2 * np.pi * (Y / m(0.22)) + ph)
    rim = np.clip(1 - np.abs(ep - m(0.16)) / m(0.12), 0, 1) * isp[cellp]
    ctrp = tcp / np.maximum(np.linalg.norm(tcp, axis=2, keepdims=True), 1e-9)
    gp = d4.groove(np.abs(ep - m(0.16)), m(0.12), 0.35 * m(0.12) * 1.4) * isp[cellp]
    sx = np.where(inside, spx + 0.0, sx + gp * ctrp[..., 0] * 0.8)
    sy = np.where(inside, spy, sy + gp * ctrp[..., 1] * 0.8)
    pt = rng.uniform(0.92, 1.0, len(ptsp))[cellp]
    tone = np.where(inside, pt, tone * (1 - 0.25 * rim))
    # pinkish/greyish feldspar, sparse thin-film hue
    tintp = np.stack([np.ones(len(ptsp)), rng.uniform(0.90, 1.0, len(ptsp)), rng.uniform(0.84, 0.97, len(ptsp))], 1)
    col = np.where(inside[..., None], tintp[cellp], col)
    film = (rng.random(len(ptsp)) < film_frac) & isp
    ph0 = rng.uniform(0, 2 * np.pi, len(ptsp))[cellp]
    along = -(tcp * np.array([0.0, 1.0])).sum(-1) / m(pheno_cm[1])
    sat = np.where(film[cellp] & inside, 0.26, 0.0)
    col = col * d4.hue_tint(ph0 + 2.4 * along, sat)
    # gentle low-frequency relief so faces are not dead flat between grains
    lf = d4.smooth_periodic(n, 0.25, 0.6, seed + 9)
    gy, gx = np.gradient(lf)
    sx += 0.9 * gx * n * 0.0004 * 100.0 * 0.04
    sy += 0.9 * gy * n * 0.0004 * 100.0 * 0.04
    sx = np.clip(sx, -0.7, 0.7); sy = np.clip(sy, -0.7, 0.7)
    alb = np.clip(tone[..., None] * col, 0.25, 1.0)
    return dict(normal=d4.pack(d4.to_normal(sx, sy)), albedo=(alb * 255 + 0.5).astype(np.uint8), mean_albedo=float(alb.mean()),
                max_tilt_deg=float(np.degrees(np.arctan(np.hypot(sx, sy).max()))),
                cells=dict(groundmass=len(pts), coarse=len(ptsb), phenocrysts=int(isp.sum()), phenocryst_area=float(inside.mean())))


def steep_tile(n=1024, size_m=0.8, seed=11):
    """Walls and steep joint faces: grains and laths elongated along u (the strike), cleavage in three discrete orientations."""
    return granite_tile(n, size_m, seed, grain_cm=(1.1, 0.45), pheno_cm=(4.0, 1.8), pheno_frac=0.18)


def bed_tile(n=1024, size_m=0.8, seed=23):
    """Bedding-plane and ceiling/floor-like faces: nearly equant grains and laths, a rotated orientation set."""
    return granite_tile(n, size_m, seed, grain_cm=(0.8, 0.6), pheno_cm=(2.8, 2.2), pheno_frac=0.15, angles_deg=(20.0, 80.0, 140.0))
