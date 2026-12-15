#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Grown theater, iteration 5b. Same rock geometry and detail tiles as iteration 5 except:
  - glow: thin strips of real geometry (the contour of each luminous stratum on the rock mesh, 1.5 mm off the surface) with their own
    UVs along the band and a 2048 x 128 emissive/alpha texture (1024 texels/m along, crisp crystalline core, soft falloff, sparse shards);
    the macro rock atlas carries no emissive any more
  - floor veins: wider, brighter fill, and a roughness difference so they read from standing eye height
  - one adjusted granite tile for the grain comparison (detail5.granite_tile with ground_deg / groove_scale)

  uv run grow5b.py --stage diag --out OUT   # previews only: grain compare, strip texture, strips on a synthetic rock, floor crop
  uv run grow5b.py --stage bake --out OUT   # textures + strip geometry (strips.npz)
  uv run grow5b.py --stage glb  --out OUT
"""
import argparse, json, sys, time
from pathlib import Path
import numpy as np
from scipy import ndimage
from scipy.spatial import cKDTree

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import grow2
import grow3 as g3
import grow4 as g4
import grow5 as g5
import textures3 as tx
import detail4 as d4
import detail5 as d5

log = g4.log
sstep = g3.sstep
hash01 = g5.hash01
BAND_P = g5.BAND_P
CORE_FRAC = 0.32  # core half-width as a fraction of the strip's half-width
TEX_M = 2.0  # metres of band per texture repeat
OFFSET_M = 0.0015
ADJ = dict(grain_cm=(1.1, 0.45), pheno_cm=(5.5, 2.6), pheno_frac=0.14, cleave_deg=(6.0, 16.0), ground_deg=(2.0, 6.0), groove_scale=0.5)  # the one grain adjustment


# ---- glow strip texture ------------------------------------------------------------------------------------------------------------------
def _pnoise(u, cycles, phases, amps):
    return sum(a * np.sin(2 * np.pi * (c * u + p)) for c, p, a in zip(cycles, phases, amps))


def strip_texture(W=2048, H=128, seed=5):
    """Emissive/alpha texture for a band strip: u along the band (periodic over TEX_M metres), v across (-1..1 = the strip's edges).
    Elongated crystal cells with their own brightness and dark borders, a crisp jagged core, a soft halo, sparse shards, slow hue and brightness drift."""
    rng = np.random.default_rng(seed)
    uu = (np.arange(W) + 0.5) / W
    vv = (np.arange(H) + 0.5) / H * 2 - 1
    U, V = np.meshgrid(uu, vv)
    hw_ref = 0.025
    X, Y = U * TEX_M, V * hw_ref
    # crystal cells, elongated along the band
    n = int(TEX_M / 0.032 * (2 * hw_ref / 0.011) * 1.0)
    pts = np.stack([rng.uniform(0, TEX_M, n), rng.uniform(-hw_ref, hw_ref, n)], 1)
    br = rng.uniform(0.45, 1.0, n)
    asp = np.array([3.0, 1.0])
    allp = np.concatenate([pts - [TEX_M, 0], pts, pts + [TEX_M, 0]]); allb = np.tile(br, 3)
    tree = cKDTree(allp / asp)
    d, ix = tree.query(np.stack([X.ravel(), Y.ravel()], 1) / asp, k=2)
    cellb = allb[ix[:, 0]].reshape(H, W)
    border = sstep(0.0, 0.0022 / 1.0, (d[:, 1] - d[:, 0]).reshape(H, W) * 1.0)  # 0 on the cell border
    # core edge: crisp, jagged
    cwid = CORE_FRAC * (0.62 + 0.5 * _pnoise(uu, (3, 7, 17), rng.random(3), (0.35, 0.25, 0.12)))
    cwid = cwid[None, :] * (0.9 + 0.28 * (cellb - 0.7))
    av = np.abs(V)
    core = 1 / (1 + np.exp(-(cwid - av) / 0.035))
    halo = 0.30 * np.exp(-(av / 0.60) ** 2) * (0.55 + 0.45 * cellb) * (1 - 0.6 * core)
    bu = 0.62 + 0.38 * np.tanh(1.4 * _pnoise(uu, (2, 5, 11), rng.random(3), (0.6, 0.4, 0.25)))
    inten = (core * (0.62 + 0.38 * cellb) * (0.55 + 0.45 * border) + halo) * bu[None, :]
    # shards: pointed slivers leaning off the band
    shard = np.zeros((H, W))
    for _ in range(26):
        u0 = rng.uniform(0, TEX_M); side = rng.choice([-1, 1]); y0 = side * rng.uniform(0.003, 0.009)
        ang = np.radians(rng.uniform(12, 50)) * rng.choice([-1, 1]); L = rng.uniform(0.007, 0.024); hw = rng.uniform(0.0011, 0.0022)
        dx, dy = np.cos(ang), side * abs(np.sin(ang)) * np.sign(ang) if False else np.sin(ang) * side
        for sh in (-TEX_M, 0.0, TEX_M):
            s = (X - (u0 + sh)) * dx + (Y - y0) * dy
            r = -(X - (u0 + sh)) * dy + (Y - y0) * dx
            m = (s > 0) & (s < L) & (np.abs(r) < hw * (1 - s / L) + 1e-5)
            shard = np.maximum(shard, m * (0.75 + 0.25 * rng.random()) * (1 - 0.35 * s / L))
    inten = np.maximum(inten, shard)
    inten *= sstep(1.0, 0.78, av)
    hue = 0.5 + 0.5 * np.tanh(1.5 * _pnoise(uu, (1, 3, 6), rng.random(3), (0.7, 0.4, 0.2)))
    TEAL = np.array([0.10, 1.0, 0.85]); BLUE = np.array([0.25, 0.75, 1.0])
    col = TEAL[None, None] * (1 - hue[None, :, None]) + BLUE[None, None] * hue[None, :, None]
    col = np.clip(col + 0.38 * (core ** 3 * cellb)[..., None], 0, 1)
    em = np.clip(inten[..., None] * col, 0, 1)
    alpha = np.clip(inten * 1.35, 0, 1)
    return (em * 255 + 0.5).astype(np.uint8), (alpha * 255 + 0.5).astype(np.uint8)


# ---- strip geometry ----------------------------------------------------------------------------------------------------------------------
def _weld(pos, nrm, idx):
    key = np.round(pos * 1e5).astype(np.int64)
    u, inv = np.unique(key, axis=0, return_inverse=True)
    inv = inv.reshape(-1)
    cnt = np.bincount(inv, minlength=len(u)).astype(np.float64)
    P = np.stack([np.bincount(inv, pos[:, k], len(u)) for k in range(3)], 1) / cnt[:, None]
    N = np.stack([np.bincount(inv, nrm[:, k], len(u)) for k in range(3)], 1)
    N /= np.maximum(np.linalg.norm(N, axis=1), 1e-9)[:, None]
    return P, N, inv[idx]


def _subdivide(P, N, T):
    nt = len(T)
    e = np.concatenate([T[:, [0, 1]], T[:, [1, 2]], T[:, [2, 0]]]); e.sort(1)
    ue, inv = np.unique(e, axis=0, return_inverse=True)
    inv = inv.reshape(-1)
    M = (P[ue[:, 0]] + P[ue[:, 1]]) / 2
    MN = N[ue[:, 0]] + N[ue[:, 1]]; MN /= np.maximum(np.linalg.norm(MN, axis=1), 1e-9)[:, None]
    mid = len(P) + inv
    m01, m12, m20 = mid[:nt], mid[nt:2 * nt], mid[2 * nt:]
    a, b, c = T.T
    T2 = np.concatenate([np.stack([a, m01, m20], 1), np.stack([m01, b, m12], 1), np.stack([m20, m12, c], 1), np.stack([m01, m12, m20], 1)])
    return np.vstack([P, M]), np.vstack([N, MN]), T2


def _chains(ka, kb):
    n = len(ka); adj = {}
    for s in range(n):
        adj.setdefault(ka[s], []).append(s); adj.setdefault(kb[s], []).append(s)
    used = np.zeros(n, bool); out = []

    def walk(s0, k0):
        seq = [k0]; s = s0; k = k0
        while True:
            used[s] = True
            k = kb[s] if ka[s] == k else ka[s]
            seq.append(k)
            nxt = [x for x in adj[k] if not used[x]]
            if not nxt:
                break
            s = nxt[0]
        return seq
    for k, v in list(adj.items()):
        if len(v) == 1 and not used[v[0]]:
            out.append(walk(v[0], k))
    for s in range(n):
        if not used[s]:
            out.append(walk(s, ka[s]))
    return out


def make_fb():
    return tx.Solid(tx.band_noise_3d(128, 8.0, 40.0, seed=18), vox=0.0125)  # the same fb RockField builds (seed 17 + 1)


def glow_strips(ch, rock, fb, log=log, subdiv=2, zmin=-2.4, step=1, minrun=0.08, clip=False, clip_cfg=(0.015, 24.0, 22.0)):
    """Contours of the luminous strata on the rock mesh -> extruded strips. Returns pos, nrm, uv, idx, stats."""
    nb = ch.N[0] / np.linalg.norm(ch.N[0])
    P, N, T = _weld(rock["pos"].astype(np.float64), rock["nrm"].astype(np.float64), rock["idx"])
    for _ in range(subdiv):
        P, N, T = _subdivide(P, N, T)
    log(f"  strips: mesh {len(P)} verts {len(T)} tris after subdivision")
    tv = P @ nb + 0.12 * fb.value(P, 0.25, 3.0)
    if clip:
        gnorm = np.cross(P[T[:, 1]] - P[T[:, 0]], P[T[:, 2]] - P[T[:, 0]]); gnorm /= np.maximum(np.linalg.norm(gnorm, axis=1), 1e-12)[:, None]
        ptree = cKDTree(P)
        clipped = 0; dropped = 0
    C = P[T].mean(1); NC = N[T].mean(1)
    q = C - 0.02 * NC
    tq = q @ ch.N.T
    i1 = np.searchsorted(ch.bounds[1], tq[:, 1]); i2 = np.searchsorted(ch.bounds[2], tq[:, 2])
    off = (hash01(i1 * 1009 + i2, 3) - 0.5) * 0.16
    V = tv[T] + off[:, None]
    tmin, tmax = V.min(1), V.max(1)
    near = P[T][:, :, 2].max(1) > zmin
    NV = len(P)
    wn_v = 0.5 + 0.5 * fb.value(P, 0.6, 19.0)
    along_v = fb.value(P, 0.9, 61.0); along2_v = fb.value(P, 2.2, 67.0); bright_v = fb.value(P, 1.4, 71.0)
    zg_v = g4.zgate(P[:, 2])
    strips_p, strips_n, strips_uv, strips_i = [], [], [], []
    nv0 = 0; nchain = 0; total_len = 0.0
    kb0, kb1 = int(np.floor(tmin.min() / BAND_P)), int(np.floor(tmax.max() / BAND_P)) + 1
    for kb in range(kb0, kb1 + 1):
        if hash01(kb, 11) >= 0.85:
            continue
        ctr = (kb + 0.5) * BAND_P + (hash01(kb, 5) - 0.5) * 0.5 * BAND_P
        levels = [(ctr, 1.0)]
        if hash01(kb, 7) < 0.45:
            levels.append((ctr + 0.11 + 0.1 * hash01(kb, 9), 0.55))
        for lev, wscale in levels:
            sel = np.nonzero(near & (tmin < lev) & (tmax >= lev))[0]
            if len(sel) == 0:
                continue
            d = V[sel] - lev
            neg = d < 0
            cr = np.stack([neg[:, 0] != neg[:, 1], neg[:, 1] != neg[:, 2], neg[:, 2] != neg[:, 0]], 1)
            ok = cr.sum(1) == 2
            sel, d, cr = sel[ok], d[ok], cr[ok]
            if len(sel) == 0:
                continue
            order = np.argsort(~cr, axis=1, kind="stable")[:, :2]
            keys, pp, nn = [], [], []
            for j in range(2):
                e = order[:, j]
                ia = T[sel, e]; ib = T[sel, (e + 1) % 3]
                da = d[np.arange(len(sel)), e]; db = d[np.arange(len(sel)), (e + 1) % 3]
                t = da / (da - db)
                lo = np.minimum(ia, ib); hi = np.maximum(ia, ib)
                tc = np.where(ia < ib, t, 1 - t)
                keys.append(lo.astype(np.int64) * NV * 0 + (lo.astype(np.int64) * NV + hi) * 8192 + np.round(tc * 4095).astype(np.int64))
                pp.append(P[ia] + (P[ib] - P[ia]) * t[:, None])
                nr = N[ia] + (N[ib] - N[ia]) * t[:, None]
                nn.append(nr / np.maximum(np.linalg.norm(nr, axis=1), 1e-9)[:, None])
            ka, kb_ = keys
            pos_of = {}
            gl = {}
            for arr_k, arr_p, arr_n in ((ka, pp[0], nn[0]), (kb_, pp[1], nn[1])):
                for j, (k, p_, n_) in enumerate(zip(arr_k.tolist(), arr_p, arr_n)):
                    pos_of[k] = (p_, n_)
                    if clip:
                        gl.setdefault(k, []).append(gnorm[sel[j]])
            for seq in _chains(ka.tolist(), kb_.tolist()):
                cp = np.array([pos_of[k][0] for k in seq]); cn = np.array([pos_of[k][1] for k in seq])
                if len(cp) < 3:
                    continue
                # per-vertex width from the same noise the old glow used: gaps where `keep` is low, taper into them
                # (look the noise up at the chain points directly)
                zg = g4.zgate(cp[:, 2])
                a1 = fb.value(cp, 0.9, 61.0); a2 = fb.value(cp, 2.2, 67.0)
                keep = sstep(0.36 - 0.95 * zg, 0.62 - 0.95 * zg, a1 * 0.5 + 0.5 + 0.2 * a2)
                wn = np.clip(0.5 + 0.5 * fb.value(cp, 0.6, 19.0), 0, 1)
                br = sstep(-0.6, 0.8, fb.value(cp, 1.4, 71.0))
                chw = 1.8 * (0.0045 + 0.0075 * wn) * wscale * (0.75 + 0.25 * br)
                w = chw * sstep(0.05, 0.55, keep) ** 0.7 * (zg > 0.02)
                if clip:
                    # keep a strip on the facet it lies on: split at creases, and shrink the width until both side edges sit on the same plane
                    gn = np.array([gl[k][0] for k in seq]); gn = gn * np.sign((gn * cn).sum(1))[:, None]
                    cre = np.zeros(len(cp), bool)
                    for i_, k in enumerate(seq):
                        if len(gl[k]) > 1 and abs(float(gl[k][0] @ gl[k][1])) < np.cos(np.radians(clip_cfg[2])):
                            cre[i_] = True
                    tgc = np.gradient(cp, axis=0); tgc /= np.maximum(np.linalg.norm(tgc, axis=1), 1e-9)[:, None]
                    sdc = np.cross(cn, tgc); sdc /= np.maximum(np.linalg.norm(sdc, axis=1), 1e-9)[:, None]
                    hwt = (w / CORE_FRAC)[:, None]
                    scale = np.zeros(len(cp))
                    for f in (0.33, 0.66, 1.0):
                        okf = np.ones(len(cp), bool)
                        for sgn in (-1, 1):
                            q = cp + sgn * sdc * hwt * f
                            _, iq = ptree.query(q)
                            okf &= (np.abs(((P[iq] - cp) * gn).sum(1)) < clip_cfg[0]) & (np.abs((N[iq] * gn).sum(1)) > np.cos(np.radians(clip_cfg[1])))
                        scale = np.where(okf, f, scale)
                    clipped += int(((scale > 0) & (scale < 1) & (w > 0)).sum()); dropped += int(((scale == 0) & (w > 0)).sum() + (cre & (w > 0)).sum())
                    w = w * scale * (~cre)
                good = w > 0.0018
                # split into runs of good vertices
                arc = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(cp, axis=0), axis=1))])
                runs = []; cur = []
                for i in range(len(cp)):
                    if good[i]:
                        cur.append(i)
                    elif cur:
                        runs.append(cur); cur = []
                if cur:
                    runs.append(cur)
                uoff = float(hash01(len(strips_p) * 131 + kb, 13))
                for r in runs:
                    if len(r) < 3 or arc[r[-1]] - arc[r[0]] < minrun:
                        continue
                    r = np.array(r)
                    if step > 1:
                        r = np.unique(np.concatenate([r[::step], r[-1:]]))
                        if len(r) < 3:
                            continue
                    pr, nr_, wr = cp[r], cn[r], w[r]
                    tg = np.gradient(pr, axis=0); tg /= np.maximum(np.linalg.norm(tg, axis=1), 1e-9)[:, None]
                    side = np.cross(nr_, tg); side /= np.maximum(np.linalg.norm(side, axis=1), 1e-9)[:, None]
                    hwt = (wr / CORE_FRAC)[:, None]
                    base = pr + nr_ * OFFSET_M
                    v0, v1 = base - side * hwt, base + side * hwt
                    u = (arc[r] - arc[r[0]]) / TEX_M + uoff
                    m = len(r)
                    vert = np.empty((2 * m, 3)); vert[0::2], vert[1::2] = v0, v1
                    nrm_ = np.repeat(nr_, 2, axis=0)
                    uv = np.empty((2 * m, 2)); uv[0::2] = np.stack([u, np.zeros(m)], 1); uv[1::2] = np.stack([u, np.ones(m)], 1)
                    k = np.arange(m - 1) * 2
                    tri = np.concatenate([np.stack([k, k + 1, k + 2], 1), np.stack([k + 1, k + 3, k + 2], 1)]) + nv0
                    strips_p.append(vert); strips_n.append(nrm_); strips_uv.append(uv); strips_i.append(tri)
                    nv0 += 2 * m; nchain += 1; total_len += float(arc[r[-1]] - arc[r[0]])
    if not strips_p:
        raise RuntimeError("no strips")
    pos = np.vstack(strips_p).astype(np.float32); nrm = np.vstack(strips_n).astype(np.float32)
    uv = np.vstack(strips_uv).astype(np.float32); idx = np.vstack(strips_i).astype(np.uint32)
    log(f"  strips: {nchain} runs, {total_len:.1f} m of band, {len(idx)} tris")
    stt = dict(runs=nchain, band_m=total_len, tris=int(len(idx)), verts=int(len(pos)))
    if clip:
        stt.update(clipped_vertices=clipped, dropped_vertices=dropped)
    return dict(pos=pos, nrm=nrm, uv=uv, idx=idx), stt


# ---- floor -------------------------------------------------------------------------------------------------------------------------------
def bake_floor5b(ch, log=log, lum=(70, 175), rough_v=0.42, offshoot=1.0, warm_rgb=(1.0, 0.97, 0.91), veins=True):
    S = g5.FLOOR_ATLAS
    x0, x1, z0, z1 = g5.FLOOR_BOX
    xs = x0 + (np.arange(S) + 0.5) / S * (x1 - x0); zs = z0 + (np.arange(S) + 0.5) / S * (z1 - z0)
    X, Z = np.meshgrid(xs.astype(np.float32), zs.astype(np.float32))
    rng = np.random.default_rng(31)
    SL, SW = 1.2, 0.6
    row = np.floor((Z - z0) / SW).astype(np.int32)
    off = (rng.random(64) * SL).astype(np.float32)[row % 64]
    col = np.floor((X - x0 + off) / SL).astype(np.int32)
    sid = (row * 131 + col * 17) % 1021
    tone_s = np.random.default_rng(5).normal(size=1024).astype(np.float32)[sid]
    rgh_s = np.random.default_rng(6).random(1024).astype(np.float32)[sid]
    uu = (X - x0 + off) / SL % 1.0; vv = (Z - z0) / SW % 1.0
    ed = np.minimum(np.minimum(uu * SL, (1 - uu) * SL), np.minimum(vv * SW, (1 - vv) * SW))
    joint = np.exp(-(ed / 0.0035) ** 2)
    nb = ch.N[0] / np.linalg.norm(ch.N[0])
    hb = np.array([nb[0], nb[2]]); hb /= max(np.linalg.norm(hb), 1e-6)
    fb = tx.Solid(tx.band_noise_3d(128, 8.0, 40.0, seed=91), vox=0.0125)
    m = 512
    gx, gz = np.meshgrid(np.linspace(x0, x1, m), np.linspace(z0, z1, m))
    lowf = fb.value(np.stack([gx.ravel(), np.zeros(m * m), gz.ravel()], 1), 3.0, 29.0).reshape(m, m)
    lowf = ndimage.zoom(lowf, S / m, order=1)[:S, :S].astype(np.float32)
    g5.OFFSHOOT_RATE = offshoot  # fewer, shorter twigs: cracks, not branches
    if veins:
        segs = g5.vein_geometry(np.random.default_rng(77))
        # iteration 5b: veins a little wider (min 5 mm, so a vein is at least ~2 texels and survives mip-mapping) and stronger
        segs = [(a, b, max(w * 1.35, 0.0045), 0.75 + 0.25 * k) for a, b, w, k in segs]
        vein = g5.rasterize_veins(segs, hb, S)
        vk = np.clip(vein * 1.25, 0, 1)
    else:  # iteration 8: no veins at all, the slab is one dark granite
        segs = []
        vk = np.zeros((S, S), np.float32)
    base = 27 + 3.0 * tone_s + 2.0 * lowf - 11 * joint
    lumv = lum[0] + lum[1] * vk  # lighter calcite fill
    cool = np.stack([base * 0.97, base * 1.0, base * 1.08], 2)
    warm = np.stack([lumv * warm_rgb[0], lumv * warm_rgb[1], lumv * warm_rgb[2]], 2)
    rgb = (cool * (1 - vk[..., None]) + warm * vk[..., None]).clip(0, 255).astype(np.uint8)
    rough_f = 0.05 + 0.06 * rgh_s + 0.25 * joint
    rough = rough_f * (1 - vk) + rough_v * vk  # polished slab, matte vein fill: they catch the reflection differently
    orm = np.stack([np.full_like(rough, 255), np.clip(rough, 0.02, 1) * 255, np.zeros_like(rough)], 2).astype(np.uint8)
    return dict(albedo=rgb, orm=orm, strike=[float(-hb[1]), float(hb[0])], rough_mean=float(rough.mean()), vein_frac=float((vk > 0.3).mean()),
                vein_segments=len(segs), vein_over_base=float((lumv.max() / base.mean())))


# ---- previews ----------------------------------------------------------------------------------------------------------------------------
def _lit_tile(t, light, zoom, size_px, tile_m=0.8):
    from PIL import Image
    s = d4.shade(t["normal"], light)
    lit = np.clip((0.06 + 0.94 * s)[..., None] * t["albedo"] / 255.0 * 1.5, 0, 1) ** (1 / 2.2)
    im = Image.fromarray((lit * 255).astype(np.uint8))
    return im


def grain_compare(out):
    from PIL import Image, ImageDraw
    tiles = [("iteration 4 voronoi tile", d4.rock_tile(1024, 0.8)), ("iteration 5 steep-face tile", d5.steep_tile(1024, 0.8)),
             ("iteration 5 bedding tile", d5.bed_tile(1024, 0.8)), ("5b candidate (flatter groundmass, bigger/steeper phenocrysts)", d5.granite_tile(1024, 0.8, 11, **ADJ))]
    light = (0.92, 0.10, 0.34)  # grazing, from +u
    ppm_half = 1830.0  # px/m seen from 0.5 m with a 1280 px wide 70 degree view
    ppm_two = 1830.0 / 4
    PW, PH = 600, 340
    sheet = Image.new("RGB", (2 * PW + 12, len(tiles) * (PH + 18) + 6), (18, 18, 22)); d = ImageDraw.Draw(sheet)
    for r, (name, t) in enumerate(tiles):
        im = _lit_tile(t, light, 1, 1024)
        # 0.5 m view: texel 1/1280 m -> 1830/1280 px
        z = ppm_half / 1280.0
        big = im.resize((int(1024 * z), int(1024 * z)), Image.BICUBIC)
        crop = big.crop((40, 40, 40 + PW, 40 + PH))
        # 2 m view: tile (0.8 m) is 366 px; tile it 2x2 and area-average
        zz = ppm_two * 0.8 / 1024
        small = im.resize((max(1, int(1024 * zz)),) * 2, Image.BOX)
        canvas = Image.new("RGB", (PW, PH))
        for ix in range(0, PW, small.width):
            for iy in range(0, PH, small.height):
                canvas.paste(small, (ix, iy))
        y = 3 + r * (PH + 18)
        d.text((4, y), f"{name}: left = seen from 0.5 m (1830 px/m), right = seen from 2 m (458 px/m); grazing light from +u", fill=(235, 235, 235))
        sheet.paste(crop, (4, y + 14)); sheet.paste(canvas, (PW + 8, y + 14))
    (out / "prev").mkdir(exist_ok=True, parents=True)
    sheet.save(out / "grain-compare.png")
    sheet.save(out / "grain-compare.jpg", quality=84)
    return {n: {k: v for k, v in t.items() if k not in ("normal", "albedo")} for n, t in tiles[1:]}


def strip_preview(out, em, al):
    """A straight band on a dark rock-ish ground at 1830 px/m (0.5 m view), emission x alpha as Godot blends it, and at 458 px/m (2 m)."""
    from PIL import Image
    rng = np.random.default_rng(3)
    H, W = 460, 1280
    ground = np.full((H, W, 3), 0.018) * (1 + 0.5 * ndimage.gaussian_filter(rng.normal(size=(H, W)), 2))[..., None]
    img = ground.copy()
    px = 1830.0
    for cy, hwm in ((90, 0.012), (300, 0.026)):
        hw = int(hwm * px / CORE_FRAC)  # total half-width in px
        for x in range(W):
            u = (x / px) / TEX_M
            col_u = int((u % 1.0) * em.shape[1])
            for yy in range(-hw, hw + 1):
                v = yy / hw
                row = int((v * 0.5 + 0.5) * (em.shape[0] - 1))
                e = em[row, col_u] / 255.0; a = al[row, col_u] / 255.0
                img[cy + yy, x] = img[cy + yy, x] * (1 - a) + 0.9 * e * a
    a = (np.clip(img, 0, 1) ** (1 / 2.2) * 255).astype(np.uint8)
    far = np.asarray(Image.fromarray(a).resize((W // 4, H // 4), Image.BOX))
    Image.fromarray(a).save(out / "strip_0p5m.png")
    canvas = np.zeros((H, W, 3), np.uint8); canvas[:far.shape[0], :far.shape[1]] = far
    Image.fromarray(np.vstack([a[:, :], np.hstack([canvas[:H // 4 + 1, :W // 4 + 1], np.zeros((H // 4 + 1, W - (W // 4 + 1), 3), np.uint8)])])).save(out / "strip_prev.png")


def load_ch(out):
    P = dict(grow2.BASE); P.update(grow2.VARIANTS[g3.VARIANT])
    C = dict(chm.CHAMBERS[P["chamber"]]); C["ramp_rise"] = 0.0
    ch = chm.Chamber(C)
    ch.fd = np.load(out / "field.npz")["fd"].astype(np.float32)
    return ch


def diag(out):
    from PIL import Image
    t0 = time.time()
    (out / "prev").mkdir(exist_ok=True)
    meta = {}
    meta["grain"] = grain_compare(out)
    em, al = strip_texture()
    Image.fromarray(em).save(out / "prev" / "strip_em.png"); Image.fromarray(al).save(out / "prev" / "strip_alpha.png")
    strip_preview(out / "prev", em, al)
    log(f"grain + strip texture ({time.time() - t0:.0f}s)")
    ch = load_ch(out)
    fl = bake_floor5b(ch, log)
    Image.fromarray(fl["albedo"][1000:1900, 1400:2600]).save(out / "prev" / "floor_crop_1to1.png")
    Image.fromarray(fl["albedo"][1000:1900, 1400:2600]).resize((600, 450), Image.BOX).save(out / "prev" / "floor_crop_half.png")
    Image.fromarray(fl["orm"][1000:1900, 1400:2600, 1]).save(out / "prev" / "floor_rough_crop.png")
    meta["floor"] = {k: v for k, v in fl.items() if k not in ("albedo", "orm")}
    z = np.load(out / "geo.npz")
    rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
    strips, st = glow_strips(ch, rock, make_fb(), log)
    meta["strips"] = st
    np.savez_compressed(out / "strips.npz", **strips)
    (out / "diag.json").write_text(json.dumps(meta, indent=1, default=str))
    log(f"diag done ({time.time() - t0:.0f}s) {meta}")


def bake(out):
    from PIL import Image
    t0 = time.time()
    (out / "tex").mkdir(exist_ok=True); (out / "prev").mkdir(exist_ok=True)
    z = np.load(out / "geo.npz")
    rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
    ch = load_ch(out)
    meta = {}
    tiles = {}
    for name, fn in (("steep08", d5.steep_tile), ("bed08", d5.bed_tile)):
        t = fn(1024, 0.8)
        Image.fromarray(t["normal"]).save(out / "tex" / f"detail_{name}_normal.png", compress_level=3)
        Image.fromarray(t["albedo"]).save(out / "tex" / f"detail_{name}_albedo.png", compress_level=3)
        tiles[name] = {k: v for k, v in t.items() if k not in ("normal", "albedo")}
    t = d4.floor_tile(n=1024, size_m=1.0)
    Image.fromarray(t["normal"]).save(out / "tex" / "detail_floor_normal.png", compress_level=3)
    Image.fromarray(t["albedo"]).save(out / "tex" / "detail_floor_albedo.png", compress_level=3)
    meta["tiles"] = tiles
    g5.strata_glow = lambda rf, ch_, p, Ns, zg: (np.zeros(len(p)), np.zeros(len(p)))  # no emissive in the macro atlas
    r = g5.bake_rock5(ch, rock, log)
    for nm in ("albedo", "orm"):
        Image.fromarray(r[nm]).save(out / "tex" / f"rock_{nm}.png", compress_level=3)
    log(f"rock baked ({time.time() - t0:.0f}s)")
    fl = bake_floor5b(ch, log)
    for nm in ("albedo", "orm"):
        Image.fromarray(fl[nm]).save(out / "tex" / f"floor_{nm}.png", compress_level=1)
    meta.update(floor_strike=fl["strike"], floor_rough_mean=fl["rough_mean"], floor_vein_frac=fl["vein_frac"], floor_vein_segments=fl["vein_segments"])
    rib = g4.bake_ribs4(log)
    for nm in ("albedo", "normal", "orm", "emissive"):
        Image.fromarray(rib[nm]).save(out / "tex" / f"rib_{nm}.png")
    em, al = strip_texture()
    Image.fromarray(em).save(out / "tex" / "strip_em.png"); Image.fromarray(al).save(out / "tex" / "strip_alpha.png")
    strips, st = glow_strips(ch, rock, make_fb(), log)
    np.savez_compressed(out / "strips.npz", **strips)
    sv, stv = glow_strips(ch, rock, make_fb(), log, step=8, minrun=0.3)
    np.savez_compressed(out / "strips_view.npz", **sv)
    meta["strips"] = st; meta["strips_viewer"] = stv
    (out / "tex" / "bake.json").write_text(json.dumps(meta, indent=1, default=str))
    log(f"bake done ({time.time() - t0:.0f}s)")


# ---- glb ---------------------------------------------------------------------------------------------------------------------------------
def make_glb5b(path, geo, tex, strips, viewer=False, tile_m=0.8, emissive=0.90, tag="5b-A", floor_clearcoat=False):
    from glb4_out import Glb4
    rock, floor, tube, blob = geo["rock"], geo["floor"], geo["tube"], geo["blob"]
    g = Glb4("worlds/grown-theater/grow5b.py")
    big = not viewer
    rk, rb, orm_r = (2048, 1024, 1024) if big else (1024, 512, 384)
    fa, fo = (4096, 2048) if big else (2048, 1024)
    qa, qn = (90, 92) if big else (76, 68)
    R = g4._resize
    t_ralb = g.texture(R(tex["rock_albedo"], rk), "jpg", qa)
    t_rorm = g.texture(R(tex["rock_orm"], orm_r), "jpg", 86)
    tsz = 1024 if big else 768
    t_sn = g.texture(R(tex["detail_steep08_normal"], tsz), "jpg", qn)
    t_bn = g.texture(R(tex["detail_bed08_normal"], tsz), "jpg", qn)
    t_falb = g.texture(R(tex["floor_albedo"], fa), "jpg", 92 if big else 84)
    t_form = g.texture(R(tex["floor_orm"], fo), "jpg", 92)
    t_fdn = g.texture(tex["detail_floor_normal"] if big else R(tex["detail_floor_normal"], 512), "jpg", qn if big else 82)
    t_balb = g.texture(R(tex["rib_albedo"], rb), "jpg", qa)
    t_bnrm = g.texture(R(tex["rib_normal"], rb), "jpg", 90 if big else 84)
    t_borm = g.texture(R(tex["rib_orm"], rb), "jpg", 86)
    t_bemi = g.texture(R(tex["rib_emissive"], rb), "png")
    # strip textures: emissive (rgb) and base colour (dark rgb + alpha = the glow's coverage)
    sem = tex["strip_em"]
    sal = tex["strip_alpha"]
    base_rgba = np.concatenate([np.full(sal.shape + (3,), 6, np.uint8), sal[..., None]], 2)
    t_sem = g.texture(sem, "png")
    t_sba = g.texture(base_rgba, "png")
    mk = {"RockSteep": {"detail": {"uv": 1, "normal": "normalTexture"}}, "RockBed": {"detail": {"uv": 1, "normal": "normalTexture"}},
          "Floor": {"detail": {"uv": 1, "normal": "normalTexture"}, "clearcoat": 1.0, "clearcoat_roughness": 0.03}}
    if big:
        for nm, key in (("RockSteep", "detail_steep08_albedo"), ("RockBed", "detail_bed08_albedo"), ("Floor", "detail_floor_albedo")):
            ta = g.texture(tex[key], "jpg", 90)
            mk[nm]["detail"]["albedo"] = ta
            mk[nm]["albedo_gain"] = round(1.0 / g4._srgb_mean_linear(tex[key]), 3)
    g.markup = mk
    e = float(emissive)
    mat_kw = dict(base_tex=t_ralb, normal_texcoord=1, orm_tex=t_rorm, rough=1.0)
    m_steep = g.material("RockSteep", normal_tex=t_sn, **mat_kw)
    m_bed = g.material("RockBed", normal_tex=t_bn, **mat_kw)
    m_floor = g.material("Floor", base_tex=t_falb, normal_tex=t_fdn, normal_texcoord=1, orm_tex=t_form, rough=1.0)
    m_strip = g.material("GlowStrip", base_tex=t_sba, rough=1.0, emis_tex=t_sem, emis_factor=(e, e, e), double=True)
    g.mats[m_strip]["alphaMode"] = "BLEND"
    m_ribs = []
    for i, (lo, hi, rel) in enumerate(g4.RIB_BANDS):
        if rel == 0:
            m_ribs.append(g.material("Rib", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0))
        else:
            m_ribs.append(g.material(f"RibGlow{i}", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0, emis_tex=t_bemi, emis_factor=(e * rel,) * 3))
    TL = tile_m
    r = float(np.median((rock["pos"] * rock["tan"][:, :3]).sum(1)[np.abs(rock["uv1"][:, 0]) > 0.5] / rock["uv1"][np.abs(rock["uv1"][:, 0]) > 0.5, 0]))
    r = min((0.8, 1.0), key=lambda x: abs(x - r))
    rock_uv1 = rock["uv1"] * (r / TL)
    sx, sz = tex["floor_strike"]
    Tn = np.array([sx, 0, sz]); Bn = np.cross([0, 1, 0], Tn)
    fp = floor["pos"]
    floor_uv1 = np.stack([fp @ Tn, -(fp @ Bn)], 1)
    floor_tan = np.tile([sx, 0.0, sz, 1.0], (len(fp), 1))
    tn = None if viewer else True
    nodes = [("Floor", g.mesh("Floor", floor["pos"], floor["nrm"], floor["idx"], m_floor, uv=floor["uv"], tan=floor_tan if tn else None, uv1=floor_uv1))]
    steep_v = np.isin(rock["mapid"], list(g5.STEEP_IDS))
    steep_t = steep_v[rock["idx"][:, 0]]
    counts = {}
    for nm, sel, mat in (("RockSteep", steep_t, m_steep), ("RockBed", ~steep_t, m_bed)):
        ids = rock["idx"][sel]
        used, inv = np.unique(ids.reshape(-1), return_inverse=True)
        counts[nm] = int(sel.sum())
        nodes.append((nm, g.mesh(nm, rock["pos"][used], rock["nrm"][used], inv.reshape(-1, 3), mat, uv=rock["uv"][used], tan=rock["tan"][used] if tn else None, uv1=rock_uv1[used])))
    nodes.append(("GlowStrips", g.mesh("GlowStrips", strips["pos"], strips["nrm"], strips["idx"], m_strip, uv=strips["uv"])))
    rib_all = g4._cat(tube, blob)
    zc = rib_all["pos"][rib_all["idx"]][:, :, 2].mean(1)
    rib_tris = 0
    for i, (lo, hi, rel) in enumerate(g4.RIB_BANDS):
        sel = (zc >= lo) & (zc < hi)
        if not sel.any():
            continue
        b = g4._sub(rib_all, sel)
        rib_tris += int(len(b["idx"]))
        nm = "Ribs" if rel == 0 else f"RibsGlow{i}"
        nodes.append((nm, g.mesh(nm, b["pos"], b["nrm"], b["idx"], m_ribs[i], uv=b["uv"], tan=b["tan"] if tn else None, col=b["col"] if tn else None)))
    if floor_clearcoat:  # KHR_materials_clearcoat for viewers that read it (three.js); the Godot client reads the PRIM_world markup above
        g.mats[m_floor]["extensions"] = {"KHR_materials_clearcoat": {"clearcoatFactor": 1.0, "clearcoatRoughnessFactor": 0.03}}
    g.build(nodes, screen_light=dict(energy=1.0, range=14.0), extras={"variant": tag, "grown_theater_5b": True, "detail_tile_m": TL, "emissive": e})
    g.env.update(ambient=[0.10, 0.10, 0.11], ambient_energy=1.0)
    size = g.write(path, "grown-theater-5b A")
    return dict(path=str(path), bytes=size, texture_bytes=g.image_bytes, strip_tris=int(len(strips["idx"])), rock_tris=counts, rib_tris=rib_tris)


def glb_stage(out):
    from PIL import Image
    Image.MAX_IMAGE_PIXELS = None
    z = np.load(out / "geo.npz")
    geo = {n: {k[len(n) + 1:]: z[k] for k in z.files if k.startswith(n + "_")} for n in ("rock", "floor", "tube", "blob")}
    names = ["rock_albedo", "rock_orm", "floor_albedo", "floor_orm", "rib_albedo", "rib_normal", "rib_orm", "rib_emissive", "strip_em", "strip_alpha",
             "detail_steep08_normal", "detail_steep08_albedo", "detail_bed08_normal", "detail_bed08_albedo", "detail_floor_normal", "detail_floor_albedo"]
    tex = {n: np.asarray(Image.open(out / "tex" / (n + ".png"))) for n in names}
    tex["floor_strike"] = json.loads((out / "tex" / "bake.json").read_text())["floor_strike"]
    s = np.load(out / "strips.npz")
    strips = {k: s[k] for k in s.files}
    sv = np.load(out / "strips_view.npz"); strips_view = {k: sv[k] for k in sv.files}
    full, view = out / "glb5b-full", out / "glb5b"
    full.mkdir(exist_ok=True); view.mkdir(exist_ok=True)
    res = {"full": make_glb5b(full / "A-theater5b.glb", geo, tex, strips, viewer=False),
           "viewer": make_glb5b(view / "A-theater5b-viewer.glb", geo, tex, strips_view, viewer=True)}
    (out / "glb5b.json").write_text(json.dumps(res, indent=1))
    log(res)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--stage", required=True, choices=["diag", "bake", "glb"])
    ap.add_argument("--out", default="out5b")
    a = ap.parse_args()
    out = Path(a.out)
    {"diag": diag, "bake": bake, "glb": glb_stage}[a.stage](out)


if __name__ == "__main__":
    main()
