#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Grown theater, iteration 7: geometry rebuild of the rock for softened, chipped, worn edges and non-planar faces.

Same chamber (joint sets, cells, protected zone, big dish chips, ribs, floor). What changes is how the field around the cells is built and
meshed:

  1. Block field. Each removed cell is the smooth intersection of its six half-spaces (Paris et al. 2020, section 4.2: radius R, here varying
     per cell and along the edges), so inside corners of the rock are filleted. Cells are united with a hard min as before (a smooth min of
     two cells that share a flush wall would groove the wall).
  2. Bevel. Convex rock edges (the arêtes) are rounded by taking min(f, blur(f)) where f is convex, with a small blur on fresh fractures and a
     large one on worn ones, mixed by a per-block and a spatial noise factor: radius varies along an edge and between blocks.
  3. Wear. Curvature-gated erosion (after Jones et al. 2010): f -= gain * convexity * noise, so edges are broken at irregular intervals; plus
     conchoidal spalls (spheres) scooped on edges and corners, one candidate per 0.3 m cell of edge.
  4. Face warp. Self-affine (H = 0.8) random-Fourier displacement of the field (gradient warp of the paper, here applied to the field value, which
     is a distance near the surface), plus soft per-bed steps along the bedding. Amplitude is masked by the protected zone and is smaller in the
     third of the room nearest the screen.
  5. Mesh at 2 cm, QEM to the budget, atlas as before; vertex normals are the normalised field gradient (smooth over bevels, chips and
     warped faces; a flat face still gets its own plane normal because the gradient of a plane is the plane normal).

  uv run grow7.py --stage geometry --variant A --src IN --out OUT   # IN has geo.npz (ribs, floor) from iteration 6
"""
import argparse, json, sys, time
from multiprocessing import Pool
from pathlib import Path
import numpy as np
from scipy import ndimage

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import grow2
import grow3 as g3
import grow4 as g4
import shell4
import edges7

log = g4.log
import os
H7 = float(os.environ.get('H7', '0.02'))
TRIS_SCALE = float(os.environ.get('TRIS_SCALE', '1.0'))
SHELL_TRIS7 = 150000
DET = g4.DETAIL_TILE

PARAMS = {
    "A": dict(R0=0.06, bevel_s=0.02, bevel_l=0.055, bevel_bias=0.0, wear1=0.8, wear2=0.3, spall_r=(0.025, 0.055), spall_p=0.35, warp=0.004, lam=[1.2, 0.6, 0.3], step=0.0, tris=SHELL_TRIS7),
    "B": dict(R0=0.08, bevel_s=0.025, bevel_l=0.08, bevel_bias=0.2, wear1=1.4, wear2=0.6, spall_r=(0.03, 0.07), spall_p=0.5, warp=0.007, lam=[1.2, 0.6, 0.3], step=0.0, tris=SHELL_TRIS7),
}


def sstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


class Feat:
    """Random-Fourier Gaussian field: octaves of wavelength lam[o], std amp[o]; wave vectors stretched along `stretch_dir` by `aniso`
    (shorter wavelength across the bedding: thin layers, long runs along the strike)."""

    def __init__(self, seed, lam, amp, J=10, aniso=1.0, stretch_dir=None):
        r = np.random.default_rng(seed)
        self.oct = []
        for l, a in zip(lam, amp):
            d = r.normal(size=(J, 3)); d /= np.linalg.norm(d, axis=1)[:, None]
            if stretch_dir is not None and aniso != 1.0:
                d = d + (aniso - 1.0) * (d @ stretch_dir)[:, None] * stretch_dir[None]
            K = d * (2 * np.pi / l)
            self.oct.append((K.T.copy(), r.uniform(0, 2 * np.pi, J), a * np.sqrt(2.0 / J)))

    def __call__(self, P):
        out = np.zeros(len(P))
        for K, ph, c in self.oct:
            out += c * np.sin(P @ K + ph).sum(1)
        return out


class Chamber7(chm.Chamber):
    def __init__(self, C, h, prm):
        super().__init__(C, h=h)
        self.prm = prm
        r = np.random.default_rng(C["seed"] + 71)
        self.Rt = (prm["R0"] * np.exp(1.1 * (self.cell_r2 - 0.5))).astype(np.float32)  # per-cell smooth-intersection radius
        self.bh = (self.cell_r2 * 0.0 + np.random.default_rng(C["seed"] + 72).random(self.cell_r2.shape)).astype(np.float32)  # per-cell bevel hash
        nb0 = self.N[0]
        self.rvar = Feat(C["seed"] + 73, [0.6, 1.3], [0.6, 0.6], J=6)  # R varies along the edge
        self.bevn = Feat(C["seed"] + 74, [0.5, 1.0], [0.7, 0.7], J=8)
        self.wn1 = Feat(C["seed"] + 75, [0.35], [1.0], J=14)
        self.wn2 = Feat(C["seed"] + 76, [0.7], [1.0], J=14)
        w = prm["warp"]
        lam = prm.get("lam", [1.2, 0.6, 0.3, 0.15])
        self.warpf = Feat(C["seed"] + 77, lam, [w * (l / 0.3) ** 0.8 for l in lam], J=10, aniso=1.7, stretch_dir=nb0)
        self.stepw = Feat(C["seed"] + 78, [0.5], [0.03], J=6)
        self.layer_off = np.random.default_rng(C["seed"] + 79).uniform(-1, 1, len(self.bounds[0]) + 2) * prm["step"]

    # calm third near the screen: warp and wear amplitude
    def calm(self, z):
        return 0.30 + 0.70 * sstep(-4.0, -1.0, z)

    def warp_mask(self, P):
        return self.amp_mask(P[:, 0], P[:, 1], P[:, 2]) * self.calm(P[:, 2])

    def wear_mask(self, P):
        return self.amp_mask(P[:, 0], P[:, 1], P[:, 2]) * (0.35 + 0.65 * self.calm(P[:, 2]))

    def step_term(self, P):
        if self.prm["step"] == 0:
            return 0.0
        t0 = P @ self.N[0] + self.stepw(P)
        b = self.bounds[0]
        i = np.clip(np.searchsorted(b, t0) - 1, 0, len(b) - 1)
        # soft ledge over 0.05 m centred on each bedding plane: lerp between the previous and the next layer's offset
        d_lo, d_hi = t0 - b[i], b[np.minimum(i + 1, len(b) - 1)] - t0
        o = self.layer_off
        v = o[i + 1]
        v = np.where(d_lo < 0.025, o[i + 1] + (o[i] - o[i + 1]) * (1 - sstep(0.0, 0.025, d_lo)) * 0.5, v)
        v = np.where(d_hi < 0.025, v + (o[np.minimum(i + 2, len(o) - 1)] - v) * (1 - sstep(0.0, 0.025, d_hi)) * 0.5, v)
        return v


_G = {}


def smax7(a, b, R):
    k = np.maximum(1 - np.abs(a - b) / R, 0)
    return np.maximum(a, b) + R * k ** 3 / 6


def _field_slab(z0):
    """Block field on one z slab: hard union of cells that are each a smooth intersection of six half-spaces."""
    ch = _G["ch"]; removed = _G["removed"]
    X, Y, Z = ch.ax
    nb = [len(b) - 1 for b in ch.bounds]
    zs = Z[z0:z0 + _G["step"]]
    x, y, z = np.meshgrid(X, Y, zs, indexing="ij")
    d0 = ch.base_w(x, y, z).astype(np.float32)
    a = ch.amp_mask(x, y, z).astype(np.float32)
    band = (np.abs(d0) < 1.0) & (a > 0.0)
    fc = d0.copy()
    if band.any():
        P = np.stack([x[band], y[band], z[band]], 1)
        t = P @ ch.N.T
        idx = [np.clip(np.searchsorted(ch.bounds[k], t[:, k], side="right") - 1, 0, nb[k] - 1) for k in range(3)]
        rv = 1.0 + 0.55 * np.clip(ch.rvar(P) / 1.2, -1, 1)
        best = np.full(len(P), 1.0, np.float64)
        for di in (-1, 0, 1):
            for dj in (-1, 0, 1):
                for dk in (-1, 0, 1):
                    ii = [np.clip(idx[0] + di, 0, nb[0] - 1), np.clip(idx[1] + dj, 0, nb[1] - 1), np.clip(idx[2] + dk, 0, nb[2] - 1)]
                    rem = removed[ii[0], ii[1], ii[2]]
                    sub = np.nonzero(rem)[0]
                    if len(sub) == 0:
                        continue
                    R = ch.Rt[ii[0][sub], ii[1][sub], ii[2][sub]] * rv[sub]
                    d = None
                    for k in range(3):
                        lo = ch.bounds[k][ii[k][sub]]; hi = ch.bounds[k][ii[k][sub] + 1]
                        a1 = lo - t[sub, k]; a2 = t[sub, k] - hi
                        d = a1 if d is None else smax7(d, a1, R)
                        d = smax7(d, a2, R)
                    best[sub] = np.minimum(best[sub], d)
        best = np.where(best < 0.99, best - 0.03, best)
        ab = a[band]
        fc[band] = (ab * np.clip(best, -1.0, 1.0) + (1 - ab) * d0[band]).astype(np.float32)
    return z0, fc


def _wear_slab(args):
    """Bevel + wear + warp on one z slab (with a halo for the blurs). Returns the new core and spall candidates."""
    z0, z1 = args
    ch = _G["ch"]; f = _G["f"]; prm = ch.prm; h = ch.h
    halo = 22
    lo, hi = max(z0 - halo, 0), min(z1 + halo, f.shape[2])
    fs = f[:, :, lo:hi]
    o = z0 - lo; n = z1 - z0
    core = fs[:, :, o:o + n]
    band_w = np.abs(core) < 0.25
    band_b = np.abs(core) < 0.20
    out = core.copy()
    cand = None
    if band_b.any():
        s1, s2 = prm["bevel_s"] / h, prm["bevel_l"] / h
        Gs = ndimage.gaussian_filter(fs, s1)[:, :, o:o + n]
        Gl = ndimage.gaussian_filter(fs, s2)[:, :, o:o + n]
        G3 = ndimage.gaussian_filter(fs, 0.06 / h)[:, :, o:o + n]
        G6 = ndimage.gaussian_filter(fs, 0.12 / h)
        ix = np.nonzero(band_b)
        X, Y, Z = ch.ax
        P = np.stack([X[ix[0]], Y[ix[1]], Z[z0 + ix[2]]], 1).astype(np.float64)
        t = P @ ch.N.T
        nbn = [len(b) - 1 for b in ch.bounds]
        cid = [np.clip(np.searchsorted(ch.bounds[k], t[:, k], side="right") - 1, 0, nbn[k] - 1) for k in range(3)]
        bh = ch.bh[cid[0], cid[1], cid[2]]
        w = np.clip(0.5 + 1.1 * (bh - 0.5) + 0.35 * np.clip(ch.bevn(P) / 1.2, -1, 1) + prm["bevel_bias"], 0, 1)
        fv = core[ix]
        mix = (1 - w) * Gs[ix] + w * Gl[ix]
        mw = ch.wear_mask(P)
        # bevel only on convex rock edges, only where the protected-zone mask allows it
        fb = np.where(fv > mix, mix, fv)
        fb = fv + (fb - fv) * np.clip(mw * 3.0, 0, 1) * prm.get("bevel_amt", 1.0)
        # wear: curvature-gated erosion
        K1 = np.maximum(fv - G3[ix], 0)
        K2 = np.maximum(fv - G6[:, :, o:o + n][ix], 0)
        S1 = sstep(-0.3, 1.0, ch.wn1(P)); S2 = sstep(-0.2, 1.0, ch.wn2(P))
        fb = fb - mw * np.minimum(prm["wear1"] * K1 * S1 + prm["wear2"] * K2 * S2, prm.get("wear_cap", 0.08))
        out[ix] = fb.astype(np.float32)
        # spall candidates: surface voxels on strongly convex edges
        sm = (np.abs(fv) < 0.011) & (K1 > 0.008) & (mw > 0.2)
        if sm.any():
            G6f = G6
            gi = [ix[0][sm], ix[1][sm], ix[2][sm] + o]
            gx = (G6f[np.minimum(gi[0] + 1, G6f.shape[0] - 1), gi[1], gi[2]] - G6f[np.maximum(gi[0] - 1, 0), gi[1], gi[2]])
            gy = (G6f[gi[0], np.minimum(gi[1] + 1, G6f.shape[1] - 1), gi[2]] - G6f[gi[0], np.maximum(gi[1] - 1, 0), gi[2]])
            gz = (G6f[gi[0], gi[1], np.minimum(gi[2] + 1, G6f.shape[2] - 1)] - G6f[gi[0], gi[1], np.maximum(gi[2] - 1, 0)])
            g = np.stack([gx, gy, gz], 1); g /= np.maximum(np.linalg.norm(g, axis=1), 1e-9)[:, None]
            cand = dict(p=P[sm], K=K1[sm].astype(np.float32), n=g, m=mw[sm])
    # warp (field value displacement) in the wider band
    ix = np.nonzero(band_w)
    if len(ix[0]):
        X, Y, Z = ch.ax
        P = np.stack([X[ix[0]], Y[ix[1]], Z[z0 + ix[2]]], 1).astype(np.float64)
        D = np.zeros(len(P))
        for s in range(0, len(P), 1500000):
            Ps = P[s:s + 1500000]
            D[s:s + 1500000] = (ch.warpf(Ps) + ch.step_term(Ps)) * ch.warp_mask(Ps)
        out[ix] += D.astype(np.float32)
    return z0, out, cand


def build_field(C, chips, prm, log=log, workers=5):
    t0 = time.time()
    ch = Chamber7(C, H7, prm)
    removed = ch.cell_removed()
    _G.update(ch=ch, removed=removed, step=32)
    f = np.empty(ch.shape, np.float32)
    nz = ch.shape[2]
    with Pool(workers) as pool:
        for z0, fc in pool.imap_unordered(_field_slab, range(0, nz, 32)):
            f[:, :, z0:z0 + fc.shape[2]] = fc
    f[0], f[-1] = 1.0, 1.0; f[:, 0], f[:, -1] = 1.0, 1.0; f[:, :, 0], f[:, :, -1] = 1.0, 1.0
    ch.f = f
    log(f"  block field {ch.shape} ({time.time() - t0:.0f}s)")
    ch._chips(log, chips)
    log(f"  big dish chips: {len(ch.chip_spec)} ({time.time() - t0:.0f}s)")
    _G["f"] = ch.f
    newf = np.empty_like(f)
    cands = []
    with Pool(workers) as pool:
        for z0, out, cand in pool.imap_unordered(_wear_slab, [(z, min(z + 24, nz)) for z in range(0, nz, 24)]):
            newf[:, :, z0:z0 + out.shape[2]] = out
            if cand is not None:
                cands.append(cand)
    newf[0], newf[-1] = 1.0, 1.0; newf[:, 0], newf[:, -1] = 1.0, 1.0; newf[:, :, 0], newf[:, :, -1] = 1.0, 1.0
    fs_ = float(prm.get("fsmooth", 0.6))
    if fs_ > 0:
        # voxel-scale comb removal: a light blur in a band around the surface only
        sm_ = ndimage.gaussian_filter(newf, fs_)
        bnd = np.abs(newf) < 0.3
        newf = np.where(bnd, sm_, newf).astype(np.float32)
    ch.f = newf
    log(f"  bevel + wear + warp ({time.time() - t0:.0f}s), {sum(len(c['p']) for c in cands)} spall candidate voxels")
    # spalls: one per 0.3 m cube of edge, chosen by convexity x random, accepted with probability spall_p
    spalls = []
    if cands:
        p = np.concatenate([c["p"] for c in cands]); K = np.concatenate([c["K"] for c in cands]); nn = np.concatenate([c["n"] for c in cands])
        r = np.random.default_rng(C["seed"] + 80)
        cell = np.floor(p / 0.3).astype(np.int64)
        key = (cell[:, 0] * 73856093) ^ (cell[:, 1] * 19349663) ^ (cell[:, 2] * 83492791)
        score = K * (0.4 + r.random(len(K)))
        order = np.lexsort((-score, key))
        first = np.concatenate([[True], key[order][1:] != key[order][:-1]])
        pick = order[first]
        acc = r.random(len(pick)) < prm["spall_p"]
        pick = pick[acc]
        r_lo, r_hi = prm["spall_r"]
        for i in pick:
            rad = r.uniform(r_lo, r_hi) * (0.75 + 0.5 * min(float(K[i]) / 0.02, 1.0))
            spalls.append((p[i] + nn[i] * 0.25 * rad, rad))
    X, Y, Z = ch.ax
    for c, rad in spalls:
        lo = np.maximum(((c - rad - 0.1 - chm.GRID_LO) / ch.h).astype(int), 0)
        hi = np.minimum(((c + rad + 0.1 - chm.GRID_LO) / ch.h).astype(int) + 2, np.array(ch.shape))
        sl = (slice(lo[0], hi[0]), slice(lo[1], hi[1]), slice(lo[2], hi[2]))
        xx, yy, zz = np.meshgrid(X[sl[0]], Y[sl[1]], Z[sl[2]], indexing="ij")
        sd = np.sqrt((xx - c[0]) ** 2 + (yy - c[1]) ** 2 + (zz - c[2]) ** 2) - rad
        ch.f[sl] = chm.smin(ch.f[sl], sd.astype(np.float32), 0.02)
    ch.f[0], ch.f[-1] = 1.0, 1.0; ch.f[:, 0], ch.f[:, -1] = 1.0, 1.0; ch.f[:, :, 0], ch.f[:, :, -1] = 1.0, 1.0
    ch._connect(log)
    log(f"  spalls: {len(spalls)} ({time.time() - t0:.0f}s)")
    return ch, len(spalls)


def gradn(ch, P, e=0.012):
    gi = lambda p: ndimage.map_coordinates(ch.f, ((p - chm.GRID_LO) / ch.h).T, order=1, mode="nearest")
    g = np.zeros_like(P)
    for i in range(3):
        d = np.zeros(3); d[i] = e
        g[:, i] = gi(P + d) - gi(P - d)
    n = np.linalg.norm(g, axis=1)
    return -g / np.maximum(n, 1e-9)[:, None]  # toward the cavity (decreasing f)


def corner_normals(ch, P3, idx, pull=0.25, thr_deg=12.0):
    """Shading normals per triangle corner. Base: the field gradient at the vertex (smooth over bevels, chips, warped faces). Where a face lies
    more than thr_deg from that (a big flat face next to a bevel, a face next to a spall rim) the corner takes the field gradient sampled
    `pull` of the way toward the face centre, i.e. the face's own normal: big faces keep their own normals, bevels and chips stay smooth."""
    nv = gradn(ch, P3)
    t3 = P3[idx]
    cen = t3.mean(1)
    pt = t3 + pull * (cen[:, None, :] - t3)
    nf = gradn(ch, pt.reshape(-1, 3)).reshape(-1, 3, 3)
    nvc = nv[idx]
    ang = np.degrees(np.arccos(np.clip((nf * nvc).sum(-1), -1, 1)))
    cn = np.where(ang[..., None] < thr_deg, nvc, nf)
    return cn, float((ang >= thr_deg).mean())


def process7(v, F, ch, atlas_res=2048, log=log):
    """As grow4.process_shell4, but corner normals come from the field gradient, and planar mapping classes use a wider cone (the faces are
    warped now)."""
    tri = v[F]
    n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    area = np.linalg.norm(n, axis=1) * 0.5
    good = area > 1e-9
    F = F[good]; tri = tri[good]; n = n[good]; area = area[good]
    n = n / (2 * area)[:, None]
    isfloor = (n[:, 1] > 0.93) & (tri[:, :, 1].max(1) < 0.10)
    log(f"  shell: {len(F)} triangles, floor {int(isfloor.sum())}")
    Ff = F[isfloor]
    fv_ids, inv = np.unique(Ff.reshape(-1), return_inverse=True)
    fpos = v[fv_ids].copy(); fpos[:, 1] = 0.0
    x0, x1, z0, z1 = g4.FLOOR_BOX
    fuv = np.stack([(fpos[:, 0] - x0) / (x1 - x0), (fpos[:, 2] - z0) / (z1 - z0)], 1)
    floor = dict(pos=fpos, nrm=np.tile([0.0, 1.0, 0.0], (len(fpos), 1)), uv=fuv, uv1=fpos[:, [0, 2]] / g4.FLOOR_TILE, idx=inv.reshape(-1, 3),
                 tan=np.tile([1.0, 0.0, 0.0, 1.0], (len(fpos), 1)))
    import xatlas
    Fr = F[~isfloor]
    rid, rinv = np.unique(Fr.reshape(-1), return_inverse=True)
    rpos = v[rid].astype(np.float32)
    rF = rinv.reshape(-1, 3).astype(np.uint32)
    tpu = float(os.environ.get('TPU0', '46.0'))
    while True:
        atlas = xatlas.Atlas()
        atlas.add_mesh(rpos, rF)
        co = xatlas.ChartOptions(); co.max_cost = float(os.environ.get('XCOST', '8.0')); po = xatlas.PackOptions()
        po.resolution = atlas_res; po.texels_per_unit = tpu; po.padding = 4; po.bruteForce = False
        atlas.generate(co, po, verbose=False)
        log(f"    xatlas try {tpu:.1f} texels/m: {atlas.width}x{atlas.height} x{atlas.atlas_count}")
        if atlas.atlas_count == 1 and atlas.width <= atlas_res and atlas.height <= atlas_res:
            break
        tpu *= 0.96
    vmapping, idx, uvs = atlas[0]
    uvs = np.asarray(uvs, np.float64)
    if uvs.max() > 1.5:
        uvs = uvs / np.array([atlas.width, atlas.height])
    P3 = rpos[vmapping].astype(np.float64)
    idx = idx.astype(np.int64).reshape(-1, 3)
    t3 = P3[idx]
    fn = np.cross(t3[:, 1] - t3[:, 0], t3[:, 2] - t3[:, 0])
    fa = np.linalg.norm(fn, axis=1) * 0.5
    fn = fn / np.maximum(2 * fa, 1e-12)[:, None]
    # one detail mapping per atlas chart (charts = connected components of the atlas vertex graph): the mapping axis follows the chart's mean normal,
    # so the mapping changes only where the atlas already has a seam (no extra vertex splits)
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components
    nVa = len(P3)
    rr = np.concatenate([idx[:, 0], idx[:, 1], idx[:, 2]]); cc = np.concatenate([idx[:, 1], idx[:, 2], idx[:, 0]])
    ncomp, lab = connected_components(coo_matrix((np.ones(len(rr)), (rr, cc)), shape=(nVa, nVa)), directed=False)
    cof = lab[idx[:, 0]]
    msum = np.zeros((ncomp, 3)); np.add.at(msum, cof, fn * fa[:, None])
    mn = msum / np.maximum(np.linalg.norm(msum, axis=1), 1e-12)[:, None]
    c = np.abs(mn @ ch.N.T)
    kbest_c = c.argmax(1)
    planar_c = c.max(1) > np.cos(np.radians(22.0))
    sgn_c = np.where((mn * ch.N[kbest_c]).sum(1) < 0, -1, 1)
    axis_c = np.abs(mn).argmax(1)
    asgn_c = np.where(mn[np.arange(ncomp), axis_c] < 0, -1, 1)
    mapid_c = np.where(planar_c, kbest_c * 2 + (sgn_c < 0), 6 + axis_c * 2 + (asgn_c < 0))
    mapid = mapid_c[cof]
    planar = planar_c[cof]
    frames = []
    for m in range(12):
        nn = (ch.N[m // 2] if m < 6 else np.eye(3)[(m - 6) // 2]) * (-1 if m % 2 else 1)
        frames.append(g4.frame_for(nn))
    FT = np.array([f[0] for f in frames]); FB = np.array([f[1] for f in frames])
    # smooth normals: the field gradient at every vertex (one normal per vertex, shared by all faces: smooth over bevels and chips)
    cn, split_frac = corner_normals(ch, P3, idx)
    log(f"  corner normals: {split_frac * 100:.1f}% of corners take their own face's field normal instead of the vertex normal")
    u1 = np.einsum("fcj,fj->fc", t3, FT[mapid]) / DET
    v1 = -np.einsum("fcj,fj->fc", t3, FB[mapid]) / DET
    uv1 = np.stack([u1, v1], 2)
    key = np.concatenate([idx.reshape(-1, 1), np.repeat(mapid, 3)[:, None], np.round(cn.reshape(-1, 3) * 60).astype(np.int64)], 1)
    uk, first, inv2 = np.unique(key, axis=0, return_index=True, return_inverse=True)
    inv2 = inv2.reshape(-1)
    vpos = P3[uk[:, 0]]; vuv = uvs[uk[:, 0]]
    vn = cn.reshape(-1, 3)[first]
    vuv1 = uv1.reshape(-1, 2)[first]
    mid = np.repeat(mapid, 3)[first]
    Tv = FT[mid]
    Tv = Tv - (Tv * vn).sum(1)[:, None] * vn
    bad = np.linalg.norm(Tv, axis=1) < 1e-6
    alt = np.cross(vn, [0, 1, 0.001]); alt /= np.maximum(np.linalg.norm(alt, axis=1), 1e-9)[:, None]
    Tv[bad] = alt[bad]
    Tv /= np.linalg.norm(Tv, axis=1)[:, None]
    rock = dict(pos=vpos, nrm=vn, uv=vuv, uv1=vuv1, tan=np.concatenate([Tv, np.ones((len(uk), 1))], 1), idx=inv2.reshape(-1, 3), mapid=mid)
    stats = dict(rock_tris=int(len(rock["idx"])), rock_verts=int(len(vpos)), floor_tris=int(len(floor["idx"])), charts=int(atlas.chart_count),
                 atlas=[int(atlas.width), int(atlas.height)], utilization=float(np.atleast_1d(atlas.utilization)[0]), texels_per_m=float(atlas.texels_per_unit),
                 area_m2=float(fa.sum()), planar_face_frac=float(planar.mean()), corner_split_frac=split_frac)
    log(f"  rock: {stats['rock_tris']} tris, {stats['rock_verts']} vertices, charts {stats['charts']}, texels/m {stats['texels_per_m']:.1f}")
    return rock, floor, stats


def reseat_ribs(ch, pos, log=log):
    f = lambda p: ndimage.map_coordinates(ch.f, ((p - chm.GRID_LO) / ch.h).T, order=1, mode="nearest")
    fv = f(pos)
    before = int((fv > 0).sum()); before3 = int((fv > 0.03).sum())
    p = pos.copy()
    for _ in range(3):
        fv = f(p)
        m = fv > -0.004
        if not m.any():
            break
        g = gradn(ch, p[m])  # toward the cavity
        p[m] = p[m] + g * (fv[m] + 0.006)[:, None]
    fa = f(p)
    near = float((np.abs(fa) < 0.03).mean())
    return p, dict(inside_before=before, inside_before_gt3cm=before3, inside_after=int((fa > 0).sum()), moved=int((np.linalg.norm(p - pos, axis=1) > 1e-6).sum()),
                   max_move=float(np.linalg.norm(p - pos, axis=1).max()), within_3cm_of_surface=near)


def geometry(out, src, variant):
    t0 = time.time()
    prm = PARAMS[variant]
    P, C, ch0 = g3.build_chamber(log)
    chips = list(ch0.chip_spec)
    ch, nsp = build_field(C, chips, prm, log)
    from skimage.measure import marching_cubes
    v, F, _, _ = marching_cubes(ch.f, 0.0, spacing=(H7, H7, H7))
    v = v.astype(np.float64) + chm.GRID_LO
    F = F.astype(np.int64)
    log(f"  marching cubes {H7 * 100:.0f} cm: {len(F)} triangles ({time.time() - t0:.0f}s)")
    n, a = shell4.face_normals(v, F)
    c = v[F].mean(1)
    sub = slice(None, None, max(1, len(c) // 3000))
    g = gradn(ch, c[sub])  # toward the cavity
    if (n[sub] * g).sum(1).mean() < 0:
        F = F[:, ::-1]
    F = np.ascontiguousarray(F)
    fl = np.abs(v[:, 1]) < 0.004
    v[fl, 1] = 0.0
    v, F = shell4.weld(v, F)
    v4, F4 = shell4.simplify(v, F, int(prm["tris"] * TRIS_SCALE) + 400, log)
    fl = np.abs(v4[:, 1]) < 0.004
    v4[fl, 1] = 0.0
    log(f"  decimated to {len(F4)} triangles ({time.time() - t0:.0f}s)")
    rock, floor, sst = process7(v4, F4, ch, log=log)
    z = np.load(Path(src) / "geo.npz")
    tube = {k[5:]: z[k] for k in z.files if k.startswith("tube_")}
    blob = {k[5:]: z[k] for k in z.files if k.startswith("blob_")}
    ribs = {}
    for nm, d in (("tube", tube), ("blob", blob)):
        d["pos"], ribs[nm] = reseat_ribs(ch, d["pos"].astype(np.float64), log)
        d["pos"] = d["pos"].astype(np.float32)
    rep = edges7.report(rock["pos"], rock["nrm"], rock["idx"])
    log("  crease runs:", json.dumps(rep))
    # coarse signed-distance field for the bake (AO) on the 6 cm grid of the plain Chamber
    ch6 = chm.Chamber(C)
    st = int(round(0.06 / H7))
    f6 = ch.f[::st, ::st, ::st][:ch6.shape[0], :ch6.shape[1], :ch6.shape[2]]
    assert f6.shape == ch6.shape, (f6.shape, ch6.shape)
    inside = f6 < 0
    d_in = ndimage.distance_transform_edt(inside).astype(np.float32) * ch6.h
    d_out = ndimage.distance_transform_edt(~inside).astype(np.float32) * ch6.h
    fd = d_out - d_in
    near = np.abs(f6) < 1.5 * ch6.h
    fd[near] = f6[near]
    np.savez_compressed(Path(out) / "field.npz", fd=fd.astype(np.float16))
    np.savez_compressed(Path(out) / "geo.npz", **{f"rock_{k}": v_ for k, v_ in rock.items()}, **{f"floor_{k}": v_ for k, v_ in floor.items()},
                        **{f"tube_{k}": v_ for k, v_ in tube.items()}, **{f"blob_{k}": v_ for k, v_ in blob.items()})
    tri = dict(floor=int(len(floor["idx"])), rock=int(len(rock["idx"])), ribs=int(len(tube["idx"]) + len(blob["idx"])))
    tri["total"] = sum(tri.values())
    (Path(out) / "geo.json").write_text(json.dumps(dict(variant=variant, params=prm, shell=sst, ribs=ribs, spalls=nsp, creases=rep, triangles=tri,
                                                        joint_normals=ch.N.tolist(), chamber=C, seconds=round(time.time() - t0, 1)), indent=1, default=str))
    # offline preview of a few blocks (shaded, smooth normals)
    from PIL import Image
    (Path(out) / "prev").mkdir(exist_ok=True)
    preview(rock, Path(out) / "prev", f"geo7{variant}")
    log(f"geometry stage done: {tri} ({time.time() - t0:.0f}s)")


VIEWS = {  # name: (eye, target)
    "rock_close": ((-2.2, 1.45, 0.95), (-3.27, 1.4, 0.78)),
    "wall_graze": ((2.6, 1.6, 2.4), (3.6, 1.8, 4.6)),
    "wall_graze2": ((-2.9, 1.7, 3.0), (-3.7, 1.9, 5.2)),
    "back": ((0.5, 1.6, 3.0), (0.6, 2.0, 6.0)),
    "spawn_left": ((0.0, 1.6, 0.5), (-3.5, 1.7, 2.5)),
}


def preview(rock, outdir, prefix, sel=None):
    from PIL import Image
    pos, nrm, idx = rock["pos"], rock["nrm"], rock["idx"]
    for name, (eye, tgt) in VIEWS.items():
        if sel and name not in sel:
            continue
        eye, tgt = np.array(eye), np.array(tgt)
        c = pos[idx].mean(1)
        keep = np.linalg.norm(c - tgt, axis=1) < 3.2
        im = edges7.render(pos, nrm, idx[keep], eye, tgt, size=(560, 420), fov=60)
        Image.fromarray(im).save(Path(outdir) / f"{prefix}-{name}.png")


def sweep(out, names, src):
    """Quick field -> mesh -> shaded previews for parameter sets given as NAME=json overrides on A (no atlas, no bake)."""
    from PIL import Image
    for spec in names:
        nm, _, js = spec.partition("=")
        prm = dict(PARAMS["A"]); prm.update(json.loads(js) if js else {})
        t0 = time.time()
        P, C, ch0 = g3.build_chamber(log)
        chips = list(ch0.chip_spec)
        ch, nsp = build_field(C, chips, prm, log)
        from skimage.measure import marching_cubes
        v, F, _, _ = marching_cubes(ch.f, 0.0, spacing=(H7, H7, H7))
        v = v.astype(np.float64) + chm.GRID_LO; F = np.ascontiguousarray(F.astype(np.int64)[:, ::-1])
        n, a = shell4.face_normals(v, F)
        c = v[F].mean(1)
        sub = slice(None, None, max(1, len(c) // 3000))
        if (n[sub] * gradn(ch, c[sub])).sum(1).mean() < 0:
            F = np.ascontiguousarray(F[:, ::-1])
        v, F = shell4.weld(v, F)
        v4, F4 = shell4.simplify(v, F, int(prm["tris"] * TRIS_SCALE) + 400, log)
        cn, sf = corner_normals(ch, v4, F4)
        sp, sn, si = v4[F4].reshape(-1, 3), cn.reshape(-1, 3), np.arange(3 * len(F4)).reshape(-1, 3)
        (Path(out) / "prev").mkdir(parents=True, exist_ok=True)
        preview(dict(pos=sp, nrm=sn, idx=si), Path(out) / "prev", nm)
        rep = edges7.report(sp, sn, si)
        log(nm, "tris", len(F4), "spalls", nsp, "split", round(sf, 3), "geo-only", json.dumps({k: rep["geometry_only"][k] for k in ("longest", "total", "over1")}), "hard", json.dumps({k: rep["hard_split"][k] for k in ("longest", "total", "over1")}), f"{time.time() - t0:.0f}s")


# ---- bake and glb ----------------------------------------------------------------------------------------------------------------------
STRIP_CLIP = (0.03, 38.0, 50.0)  # iteration 6: (0.015, 24, 22): looser, so only truly floating segments are dropped


def bake7(out, variant, tex5b):
    """Rock macro atlas on the new mesh, P tiles, floor as iteration 6, glow strips re-grown on the new surface."""
    from PIL import Image
    import grow5 as g5
    import grow5b as b5
    import grow6 as g6
    import detail4 as d4
    t0 = time.time()
    out = Path(out); (out / "tex").mkdir(exist_ok=True); (out / "prev").mkdir(exist_ok=True)
    meta = {}
    for nm, sd, ang, strike in (("steep08", 41, (0.0, 60.0, 120.0), 0.0), ("bed08", 77, (20.0, 80.0, 140.0), 30.0)):
        g6.seed = sd
        t = g6.tile_P6(sd, ang, strike)
        Image.fromarray(t["normal"]).save(out / "tex" / f"detailP_{nm}_normal.png", compress_level=3)
        Image.fromarray(t["albedo"]).save(out / "tex" / f"detailP_{nm}_albedo.png", compress_level=3)
        meta[nm] = {k: v for k, v in t.items() if k not in ("normal", "albedo")}
    ch = b5.load_ch(out)
    z = np.load(out / "geo.npz")
    rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
    g5.strata_glow = lambda rf, ch_, p, Ns, zg: (np.zeros(len(p)), np.zeros(len(p)))  # no emissive in the macro atlas
    r = g5.bake_rock5(ch, rock, log)
    for nm in ("albedo", "orm"):
        Image.fromarray(r[nm]).save(out / "tex" / f"rock_{nm}.png", compress_level=3)
    log(f"rock baked ({time.time() - t0:.0f}s)")
    fl = b5.bake_floor5b(ch, log, lum=(44, 70), rough_v=0.20, offshoot=0.30, warm_rgb=(1.0, 0.98, 0.94))
    for nm in ("albedo", "orm"):
        Image.fromarray(fl[nm]).save(out / "tex" / f"floor_{nm}.png", compress_level=1)
    meta.update(floor_strike=fl["strike"], floor_vein_frac=fl["vein_frac"], floor_vein_segments=fl["vein_segments"])
    sub = int(os.environ.get("STRIP_SUBDIV", "1"))
    strips, st = b5.glow_strips(ch, rock, b5.make_fb(), log, subdiv=sub, clip=True, clip_cfg=STRIP_CLIP)
    np.savez_compressed(out / "strips.npz", **strips)
    sv, stv = b5.glow_strips(ch, rock, b5.make_fb(), log, subdiv=sub, step=8, minrun=0.3, clip=True, clip_cfg=STRIP_CLIP)
    np.savez_compressed(out / "strips_view.npz", **sv)
    meta["strips"] = st; meta["strips_viewer"] = stv
    (out / "tex" / "bake7.json").write_text(json.dumps(meta, indent=1, default=str))
    log(f"bake7 done ({time.time() - t0:.0f}s) {meta}")


def glb7(out, variant, tex5b, dest):
    from PIL import Image
    import grow5b as b5
    Image.MAX_IMAGE_PIXELS = None
    out = Path(out)
    z = np.load(out / "geo.npz")
    geo = {n: {k[len(n) + 1:]: z[k] for k in z.files if k.startswith(n + "_")} for n in ("rock", "floor", "tube", "blob")}
    t5 = Path(tex5b)
    tex = {n: np.asarray(Image.open(t5 / (n + ".png"))) for n in ["rib_albedo", "rib_normal", "rib_orm", "rib_emissive", "strip_em", "strip_alpha",
                                                                    "detail_floor_normal", "detail_floor_albedo"]}
    for n in ("rock_albedo", "rock_orm", "floor_albedo", "floor_orm"):
        tex[n] = np.asarray(Image.open(out / "tex" / (n + ".png")))
    for nm in ("steep08", "bed08"):
        tex[f"detail_{nm}_normal"] = np.asarray(Image.open(out / "tex" / f"detailP_{nm}_normal.png"))
        tex[f"detail_{nm}_albedo"] = np.asarray(Image.open(out / "tex" / f"detailP_{nm}_albedo.png"))
    tex["floor_strike"] = json.loads((out / "tex" / "bake7.json").read_text())["floor_strike"]
    s = np.load(out / "strips.npz"); strips = {k: s[k] for k in s.files}
    sv = np.load(out / "strips_view.npz"); strips_view = {k: sv[k] for k in sv.files}
    dest = Path(dest); dest.mkdir(parents=True, exist_ok=True)
    full = dest.parent / (dest.name + "-full"); full.mkdir(exist_ok=True)
    res = {}
    res["full"] = b5.make_glb5b(full / f"{variant}-theater7.glb", geo, tex, strips, viewer=False)
    res["viewer"] = b5.make_glb5b(dest / f"{variant}-theater7-viewer.glb", geo, tex, strips_view, viewer=True)
    log(variant, res["full"]["bytes"], res["viewer"]["bytes"])
    (out / f"glb7{variant}.json").write_text(json.dumps(res, indent=1))


def diag(out):
    prm = dict(PARAMS["A"])
    P, C, ch0 = g3.build_chamber(log)
    chips = list(ch0.chip_spec)
    ch, nsp = build_field(C, chips, prm, log)
    f0 = _G["f"]
    gi = lambda f, p: ndimage.map_coordinates(f, ((p - chm.GRID_LO) / H7).T, order=1, mode="nearest")
    rows = []
    for (x, z) in ((3.9, 4.7), (3.7, 4.3), (4.0, 5.0)):
        ys = np.arange(1.0, 2.6, 0.01)
        p = np.stack([np.full_like(ys, x), ys, np.full_like(ys, z)], 1)
        a, b = gi(f0, p), gi(ch.f, p)
        zc0 = ys[np.nonzero(np.diff(np.sign(a)))[0]]; zc1 = ys[np.nonzero(np.diff(np.sign(b)))[0]]
        log(f"col x={x} z={z}: zero crossings before {np.round(zc0, 3).tolist()} after {np.round(zc1, 3).tolist()}")
        for y0 in zc1[:2]:
            m = (ys > y0 - 0.1) & (ys < y0 + 0.1)
            log("   y, f_before, f_after:", [(round(float(y), 2), round(float(u), 4), round(float(v), 4)) for y, u, v in zip(ys[m][::2], a[m][::2], b[m][::2])])
    # gradient magnitude statistics on the surface in the region
    X, Y, Z = ch.ax
    reg = (slice(int((3.0 - chm.GRID_LO[0]) / H7), int((4.6 - chm.GRID_LO[0]) / H7)), slice(int((1.0 - chm.GRID_LO[1]) / H7), int((2.4 - chm.GRID_LO[1]) / H7)),
           slice(int((3.5 - chm.GRID_LO[2]) / H7), int((5.5 - chm.GRID_LO[2]) / H7)))
    for nm, f in (("before", f0), ("after", ch.f)):
        sub = f[reg]
        g = np.gradient(sub, H7)
        gm = np.sqrt(g[0] ** 2 + g[1] ** 2 + g[2] ** 2)
        near = np.abs(sub) < 0.01
        log(nm, "surface voxels", int(near.sum()), "|grad f| percentiles 5/25/50/75/95:", np.round(np.percentile(gm[near], [5, 25, 50, 75, 95]), 3).tolist())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--stage", required=True, choices=["geometry", "metric", "preview", "sweep", "bake", "glb", "diag"])
    ap.add_argument("--variant", default="A")
    ap.add_argument("--src", default="in")
    ap.add_argument("--out", default="out7")
    ap.add_argument("--sets", default="")
    ap.add_argument("--tex5b", default="/w/tex5b")
    ap.add_argument("--dest", default="out/glb7")
    a = ap.parse_args()
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    if a.stage == "geometry":
        geometry(out, a.src, a.variant)
    elif a.stage == "diag":
        diag(out)
    elif a.stage == "bake":
        bake7(out, a.variant, a.tex5b)
    elif a.stage == "glb":
        glb7(out, a.variant, a.tex5b, a.dest)
    elif a.stage == "sweep":
        sweep(out, a.sets.split(";"), a.src)
    elif a.stage in ("metric", "preview"):
        z = np.load(Path(a.src) / "geo.npz")
        rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
        if a.stage == "metric":
            rep = edges7.report(rock["pos"], rock["nrm"], rock["idx"])
            (out / "creases.json").write_text(json.dumps(rep, indent=1))
            log(json.dumps(rep, indent=1))
        else:
            (out / "prev").mkdir(exist_ok=True)
            preview(rock, out / "prev", a.variant)


if __name__ == "__main__":
    main()
