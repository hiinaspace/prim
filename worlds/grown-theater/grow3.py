#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Grown theater, iteration 3: materials and microdetail on the T2 geometry (same seeds as iteration 2, floor made flat).

  uv run worlds/grown-theater/grow3.py --stage geometry --out OUT     # field, shell mesh, atlas, ribs, cameras  -> OUT/geo.npz, geo.json
  uv run worlds/grown-theater/grow3.py --stage bake --out OUT         # rock/rib/floor textures                    -> OUT/tex/*.png
  uv run worlds/grown-theater/grow3.py --stage glb --out OUT          # A, B, C glbs (full and viewer copies)

Rock "geodigital": layered stone whose beds follow one 3D bedding direction through the whole chamber; veins are a 3D Swift-Hohenberg
pattern (a pattern-forming PDE) sampled as a solid texture, crystals are a five-fold quasiperiodic interference field restricted to a few
beds; baked per atlas texel from the 3D functions, so layers and veins continue across blocks and fracture faces.
Ribs "biodigital": Gray-Scott reaction-diffusion tile wrapped once around every tube (so the pattern scales with thickness), advancing
along the growth coordinate V = integral of ds / (2 pi r) from the root.
"""
import argparse, json, sys, time
from pathlib import Path
import numpy as np
from scipy import ndimage

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import grow
import grow2
import textures3 as tx
from glb3_out import Glb3, SCREEN_W, SCREEN_H, SCREEN_Y, SCREEN_Z

VARIANT = "T2-mixed-half"
SMOOTH_DEG = 38.0
ATLAS = 2048
RIB_TEX = 1024
FLOOR_TEX = 1024
FLOOR_BOX = (-8.5, 8.5, -7.0, 8.5)  # x0 x1 z0 z1 for the floor's planar UV


def log(*a):
    print(*a, flush=True)


def sstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


# ---- geometry --------------------------------------------------------------------------------------------------------------------
def build_chamber(log=log):
    P = dict(grow2.BASE); P.update(grow2.VARIANTS[VARIANT])
    C = dict(chm.CHAMBERS[P["chamber"]])
    C["ramp_rise"] = 0.0  # flat floor: the loader has no collision, so no rake
    ch = chm.Chamber(C)
    ch.field(log)
    return P, C, ch


def smooth_corner_normals(pv, fn, area, nV, thr_deg):
    """pv (F,3) welded vertex ids per corner, fn (F,3) unit face normals. Angle-thresholded area-weighted corner normals: faces around a
    vertex join the average only when within thr_deg of this corner's face. Real fracture edges (steeper) stay crisp."""
    F = len(pv)
    pvf = pv.reshape(-1)
    fid = np.repeat(np.arange(F), 3)
    order = np.argsort(pvf, kind="stable")
    sv, sf = pvf[order], fid[order]
    starts = np.searchsorted(sv, np.arange(nV))
    counts = np.bincount(sv, minlength=nV)
    D = int(counts.max())
    inc = -np.ones((nV, D), np.int64)
    inc[sv, np.arange(len(sv)) - starts[sv]] = sf
    out = np.zeros((F * 3, 3))
    cth = np.cos(np.radians(thr_deg))
    for s in range(0, F * 3, 60000):
        g = inc[pvf[s:s + 60000]]
        ok = g >= 0
        g0 = np.where(ok, g, 0)
        gn = fn[g0]
        cosang = (gn * fn[fid[s:s + 60000]][:, None, :]).sum(-1)
        w = ok & (cosang > cth)
        out[s:s + 60000] = (w[..., None] * area[g0][..., None] * gn).sum(1)
    out /= np.maximum(np.linalg.norm(out, axis=1), 1e-12)[:, None]
    return out.reshape(F, 3, 3)


def process_shell(v, F, log=log):
    tri = v[F]
    n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    area = np.linalg.norm(n, axis=1) * 0.5
    good = area > 1e-9
    F = F[good]; tri = tri[good]; n = n[good]; area = area[good]
    n = n / (2 * area)[:, None]
    isfloor = (n[:, 1] > 0.93) & (tri[:, :, 1].max(1) < 0.10)
    log(f"  shell: {len(F)} triangles, floor {int(isfloor.sum())}")
    # floor: flat at y=0, planar UV, normal straight up
    Ff = F[isfloor]
    fv_ids, inv = np.unique(Ff.reshape(-1), return_inverse=True)
    fpos = v[fv_ids].copy()
    fpos[:, 1] = np.where(fpos[:, 1] < 0.12, 0.0, fpos[:, 1])
    x0, x1, z0, z1 = FLOOR_BOX
    fuv = np.stack([(fpos[:, 0] - x0) / (x1 - x0), (fpos[:, 2] - z0) / (z1 - z0)], 1)
    floor = dict(pos=fpos, nrm=np.tile([0.0, 1.0, 0.0], (len(fpos), 1)), uv=fuv, idx=inv.reshape(-1, 3),
                 tan=np.tile([1.0, 0.0, 0.0, 1.0], (len(fpos), 1)))
    # rock: xatlas charts, then angle-split smooth normals across seams (adjacency by original vertex id)
    import xatlas
    Fr = F[~isfloor]
    rid, rinv = np.unique(Fr.reshape(-1), return_inverse=True)
    rpos = v[rid].astype(np.float32)
    rF = rinv.reshape(-1, 3).astype(np.uint32)
    t0 = time.time()
    tpu = 68.0  # texels per metre: lower it until everything fits one ATLAS x ATLAS page
    while True:
        atlas = xatlas.Atlas()
        atlas.add_mesh(rpos, rF)
        co = xatlas.ChartOptions()
        po = xatlas.PackOptions()
        po.resolution = ATLAS
        po.texels_per_unit = tpu
        po.padding = 4
        po.bruteForce = False
        atlas.generate(co, po, verbose=False)
        log(f"    xatlas try {tpu:.1f} texels/m: {atlas.width}x{atlas.height} x{atlas.atlas_count}")
        if atlas.atlas_count == 1 and atlas.width <= ATLAS and atlas.height <= ATLAS:
            break
        tpu *= 0.96
    vmapping, idx, uvs = atlas[0]
    uvs = np.asarray(uvs, np.float64)
    if uvs.max() > 1.5:
        uvs = uvs / np.array([atlas.width, atlas.height])
    log(f"  xatlas: {len(rF)} -> {len(idx)} tris, {len(vmapping)} vertices (from {len(rpos)}), {atlas.chart_count} charts, atlas {atlas.width}x{atlas.height} x{atlas.atlas_count}, "
        f"utilization {float(np.atleast_1d(atlas.utilization)[0]):.3f}, texels/m {atlas.texels_per_unit:.1f} ({time.time() - t0:.0f}s)")
    P3 = rpos[vmapping].astype(np.float64)
    idx = idx.astype(np.int64).reshape(-1, 3)
    t3 = P3[idx]
    fn = np.cross(t3[:, 1] - t3[:, 0], t3[:, 2] - t3[:, 0])
    fa = np.linalg.norm(fn, axis=1) * 0.5
    fn = fn / np.maximum(2 * fa, 1e-12)[:, None]
    pv = vmapping[idx].astype(np.int64)
    cn = smooth_corner_normals(pv, fn, fa, len(rpos), SMOOTH_DEG)  # (F,3,3)
    # face tangents from the UV mapping
    e1, e2 = t3[:, 1] - t3[:, 0], t3[:, 2] - t3[:, 0]
    uv3 = uvs[idx]
    d1, d2 = uv3[:, 1] - uv3[:, 0], uv3[:, 2] - uv3[:, 0]
    det = d1[:, 0] * d2[:, 1] - d1[:, 1] * d2[:, 0]
    ft = (e1 * d2[:, 1:2] - e2 * d1[:, 1:2]) / np.where(np.abs(det) < 1e-18, 1e-18, det)[:, None]
    ft /= np.maximum(np.linalg.norm(ft, axis=1), 1e-12)[:, None]
    # merge corners: same atlas vertex and (almost) same normal
    key = np.concatenate([idx.reshape(-1, 1), np.round(cn.reshape(-1, 3) * 400).astype(np.int64)], 1)
    uk, first, inv2 = np.unique(key, axis=0, return_index=True, return_inverse=True)
    vpos = P3[uk[:, 0]]
    vuv = uvs[uk[:, 0]]
    vn = cn.reshape(-1, 3)[first]
    tsum = np.zeros((len(uk), 3))
    np.add.at(tsum, inv2.reshape(-1), np.repeat(ft, 3, axis=0))
    tsum -= (tsum * vn).sum(1)[:, None] * vn
    bad = np.linalg.norm(tsum, axis=1) < 1e-9
    alt = np.cross(vn, [0, 1, 0]); alt /= np.maximum(np.linalg.norm(alt, axis=1), 1e-9)[:, None]
    tsum[bad] = alt[bad]
    tsum /= np.linalg.norm(tsum, axis=1)[:, None]
    rock = dict(pos=vpos, nrm=vn, uv=vuv, tan=np.concatenate([tsum, np.ones((len(uk), 1))], 1), idx=inv2.reshape(-1, 3))
    area_m2 = float(fa.sum())
    log(f"  rock: {len(rock['idx'])} tris, {len(vpos)} vertices after normal split, surface {area_m2:.0f} m2, smoothing {SMOOTH_DEG} deg")
    stats = dict(rock_tris=int(len(rock["idx"])), rock_verts=int(len(vpos)), floor_tris=int(len(floor["idx"])), charts=int(atlas.chart_count),
                 atlas=[int(atlas.width), int(atlas.height)], utilization=float(np.atleast_1d(atlas.utilization)[0]), texels_per_m=float(atlas.texels_per_unit), area_m2=area_m2)
    return rock, floor, stats


# ---- ribs ------------------------------------------------------------------------------------------------------------------------
def icosphere(sub):
    t = (1 + 5 ** 0.5) / 2
    V = np.array([(-1, t, 0), (1, t, 0), (-1, -t, 0), (1, -t, 0), (0, -1, t), (0, 1, t), (0, -1, -t), (0, 1, -t), (t, 0, -1), (t, 0, 1), (-t, 0, -1), (-t, 0, 1)], float)
    V /= np.linalg.norm(V, axis=1)[:, None]
    Fc = np.array([(0, 11, 5), (0, 5, 1), (0, 1, 7), (0, 7, 10), (0, 10, 11), (1, 5, 9), (5, 11, 4), (11, 10, 2), (10, 7, 6), (7, 1, 8), (3, 9, 4), (3, 4, 2), (3, 2, 6),
                   (3, 6, 8), (3, 8, 9), (4, 9, 5), (2, 4, 11), (6, 2, 10), (8, 6, 7), (9, 8, 1)])
    for _ in range(sub):
        V = list(V); cache = {}; nf = []

        def mid(a, b):
            k = (min(a, b), max(a, b))
            if k not in cache:
                m = (V[a] + V[b]) / 2; V.append(m / np.linalg.norm(m)); cache[k] = len(V) - 1
            return cache[k]
        for a, b, c in Fc:
            ab, bc, ca = mid(a, b), mid(b, c), mid(c, a)
            nf += [(a, ab, ca), (b, bc, ab), (c, ca, bc), (ab, bc, ca)]
        V = np.array(V); Fc = np.array(nf)
    return V, Fc


def sweep3(G, P, rng_seed=7):
    """Rib tubes with UVs (u around, v = growth coordinate), TANGENT, COLOR_0, and node blobs. Geometry follows grow.sweep (same nodes,
    radii and Hermite sub-segments) with: closed UV seam (sides+1 vertices per ring), more sides, subdivided blobs. Returns dict."""
    pos0, rad, parent, kids = G["pos"], G["rad"], G["parent"], G["kids"]
    nodes = sorted(parent.keys())
    nid = {n: i for i, n in enumerate(nodes)}
    pn = grow.displace(pos0[nodes], P, P["seed"])
    bad = G["keep"](pn)
    pn[bad] = pos0[nodes][bad]
    rng = np.random.default_rng(rng_seed)
    sm = P["smooth"]
    nsub = 3 if sm > 0 else 1
    # sub-segment lists per edge
    edges = []  # (a_idx, b_idx, [pts], [rs], kind)
    for c, p in parent.items():
        if p < 0:
            continue
        a, b = nid[p], nid[c]
        pa, pb = pn[a], pn[b]
        pts = [pa]
        gp = parent.get(p, -1)
        t0 = (pb - pn[nid[gp]]) / 2 if gp >= 0 else pb - pa
        chn = kids.get(c)
        t1 = (pn[nid[max(chn, key=lambda k: rad[k])]] - pa) / 2 if chn else pb - pa
        t0 = sm * t0 + (1 - sm) * (pb - pa); t1 = sm * t1 + (1 - sm) * (pb - pa)
        for k in range(1, nsub):
            t = k / nsub
            h00, h10, h01, h11 = 2 * t**3 - 3 * t**2 + 1, t**3 - 2 * t**2 + t, -2 * t**3 + 3 * t**2, t**3 - t**2
            pts.append(h00 * pa + h10 * t0 + h01 * pb + h11 * t1)
        pts.append(pb)
        cum = np.cumsum([0] + [np.linalg.norm(pts[i + 1] - pts[i]) for i in range(len(pts) - 1)])
        rs = rad[p] + (rad[c] - rad[p]) * cum / cum[-1]
        edges.append((a, b, pts, rs, 0))
    for (a_n, b_n), e in G["extra"].items():
        a, b = nid[a_n], nid[b_n]
        r = max(P["r0"] * 0.8, 0.5 * min(rad[a_n], rad[b_n]))
        edges.append((a, b, [pn[a], pn[b]], np.array([r, r]), 1))

    def dV(L, r0, r1):
        r0, r1 = max(r0, 1e-4), max(r1, 1e-4)
        return (L * np.log(r1 / r0) / (r1 - r0) if abs(r1 - r0) > 1e-6 * r0 else L / r0) / (2 * np.pi)
    # growth coordinate per node, parents before children
    Vn = {}
    roots = [n for n, p in parent.items() if p < 0]
    for r in roots:
        Vn[r] = float(rng.random())
    order = list(roots)
    i = 0
    while i < len(order):
        for c in kids.get(order[i], []):
            order.append(c)
        i += 1
    edge_of = {}
    for e in edges:
        if e[4] == 0:
            edge_of[nodes[e[1]]] = e
    for n in order:
        if n in Vn:
            continue
        a, b, pts, rs, _ = edge_of[n]
        Vn[n] = Vn[nodes[a]] + sum(dV(np.linalg.norm(pts[i + 1] - pts[i]), rs[i], rs[i + 1]) for i in range(len(pts) - 1))
    # sub-segment table: p0, p1, r0, r1, v0
    S = []
    for a, b, pts, rs, kind in edges:
        v0 = Vn[nodes[a]] if kind == 0 else Vn[nodes[a]] + 0.37
        for i in range(len(pts) - 1):
            L = np.linalg.norm(pts[i + 1] - pts[i])
            S.append((pts[i], pts[i + 1], rs[i], rs[i + 1], v0))
            v0 += dV(L, rs[i], rs[i + 1])
    for st in G.get("stubs", []):
        S.append((st[0], st[1], st[2], st[3], 0.5))
    P0 = np.array([s[0] for s in S]); P1 = np.array([s[1] for s in S]); R0 = np.array([s[2] for s in S]); R1 = np.array([s[3] for s in S]); V0 = np.array([s[4] for s in S])
    d = P1 - P0
    L = np.linalg.norm(d, axis=1)
    d = d / L[:, None]
    h = np.where(np.abs(d[:, 1:2]) < 0.9, [[0, 1, 0]], [[1, 0, 0]])
    u = np.cross(d, h); u /= np.linalg.norm(u, axis=1)[:, None]
    w = np.cross(d, u)
    V1 = V0 + np.array([dV(L[i], R0[i], R1[i]) for i in range(len(S))])
    out = {k: [] for k in ("pos", "nrm", "uv", "tan", "col", "idx")}
    base = 0
    rmx = np.maximum(R0, R1)
    for sides, sel in ((6, rmx < 0.022), (8, (rmx >= 0.022) & (rmx < 0.045)), (10, (rmx >= 0.045) & (rmx < 0.09)), (12, rmx >= 0.09)):
        ii = np.where(sel)[0]
        if not len(ii):
            continue
        th = np.arange(sides + 1) * 2 * np.pi / sides + (0.5 if sides % 2 == 0 else 0.0) * 2 * np.pi / sides
        ring = np.cos(th)[None, :, None] * u[ii, None, :] + np.sin(th)[None, :, None] * w[ii, None, :]
        tg = -np.sin(th)[None, :, None] * u[ii, None, :] + np.cos(th)[None, :, None] * w[ii, None, :]
        m = len(ii)
        s1 = sides + 1
        v0 = P0[ii, None, :] + ring * R0[ii, None, None]; v1 = P1[ii, None, :] + ring * R1[ii, None, None]
        out["pos"] += [v0.reshape(-1, 3), v1.reshape(-1, 3)]
        out["nrm"] += [ring.reshape(-1, 3)] * 2
        tan4 = np.concatenate([tg, -np.ones((m, s1, 1))], 2).reshape(-1, 4)  # N x T = d, so w=-1 makes B = -d (the +V direction is image 'down')
        out["tan"] += [tan4, tan4]
        uu = (np.arange(s1) / sides)[None, :].repeat(m, 0)
        out["uv"] += [np.stack([uu, V0[ii, None].repeat(s1, 1)], 2).reshape(-1, 2), np.stack([uu, V1[ii, None].repeat(s1, 1)], 2).reshape(-1, 2)]
        young = lambda r: np.clip(1 - r / 0.06, 0, 1)
        for rr in (R0, R1):
            y = young(rr[ii])[:, None].repeat(s1, 1)[..., None]
            out["col"].append((np.array([0.80, 0.84, 0.76]) * (1 - y) + np.array([1.12, 1.08, 0.92]) * y).reshape(-1, 3))
        k = np.arange(sides)
        a = np.arange(m)[:, None] * s1 + k[None]; b = a + 1
        o1 = base + m * s1
        out["idx"].append(np.stack([base + a, base + b, o1 + b, base + a, o1 + b, o1 + a], -1).reshape(-1, 3))
        base += 2 * m * s1
    tube_tris = int(sum(len(i) for i in out["idx"]))
    # node blobs
    inc = np.zeros(len(nodes), int)
    jr = np.zeros(len(nodes))
    for a, b, pts, rs, kind in edges:
        inc[a] += 1; inc[b] += 1
        jr[a] = max(jr[a], rs[0]); jr[b] = max(jr[b], rs[-1])
    ji = np.where((inc >= 3) | (inc == 1))[0]
    ico0, ico1 = icosphere(0), icosphere(1)
    blob = {k: [] for k in ("pos", "nrm", "uv", "tan", "col", "idx")}
    blob_glow = []
    nb = 0
    for j in ji:
        iv, itf = ico1 if jr[j] > 0.035 else ico0
        pos = pn[j] + iv[itf.reshape(-1)] * (jr[j] * 1.12)
        dirs = iv[itf.reshape(-1)]
        uu = np.arctan2(dirs[:, 2], dirs[:, 0]) / (2 * np.pi) + 0.5
        vv = Vn[nodes[j]] + np.arccos(np.clip(dirs[:, 1], -1, 1)) / (2 * np.pi)
        uu = uu.reshape(-1, 3)
        span = uu.max(1) - uu.min(1)
        fix = span > 0.5
        uu[fix] = np.where(uu[fix] < 0.5, uu[fix] + 1.0, uu[fix])
        uu = uu.reshape(-1)
        tgt = np.cross(dirs, [0, 1, 0.001]); tgt /= np.maximum(np.linalg.norm(tgt, axis=1), 1e-9)[:, None]
        n3 = len(pos)
        blob["pos"].append(pos); blob["nrm"].append(dirs); blob["uv"].append(np.stack([uu, vv], 1))
        blob["tan"].append(np.concatenate([tgt, np.ones((n3, 1))], 1)); blob["col"].append(np.tile([0.95, 0.97, 0.92], (n3, 1)))
        blob["idx"].append(np.arange(n3).reshape(-1, 3) + nb)
        nb += n3
        blob_glow.append(bool(inc[j] == 1 or rng.random() < 0.35))
    glow_tri = np.repeat(np.array(blob_glow), [len(x) for x in blob["idx"]])
    blob_all = {k: np.concatenate(v) for k, v in blob.items()}
    key = np.round(np.concatenate([blob_all["pos"] * 1e4, blob_all["uv"] * 1e3], 1)).astype(np.int64)
    _, first, inv = np.unique(key, axis=0, return_index=True, return_inverse=True)
    inv = inv.reshape(-1)
    blob_all = {k: (v[first] if k != "idx" else inv[v]) for k, v in blob_all.items()}  # share vertices except across the UV seam
    tube = {k: np.concatenate(v) for k, v in out.items()}
    stats = dict(segments=len(S), tube_tris=tube_tris, blobs=int(len(ji)), glow_blobs=int(sum(blob_glow)), blob_tris=int(len(blob_all["idx"])), vmax=float(max(Vn.values())))
    # nodes for the camera pick: positions, incident count, radius
    info = dict(pos=pn, inc=inc, jr=jr)
    return tube, dict(blob_all, glow_tri=glow_tri), stats, info


# ---- cameras ---------------------------------------------------------------------------------------------------------------------
def pick_close_cameras(ch, rock, info, cams):
    rng = np.random.default_rng(11)
    pos, idx = rock["pos"], rock["idx"]
    tri = pos[idx]
    c = tri.mean(1)
    n = rock["nrm"][idx].mean(1)
    n /= np.linalg.norm(n, axis=1)[:, None]
    ok = (np.abs(n[:, 1]) < 0.35) & (c[:, 1] > 1.0) & (c[:, 1] < 2.0) & (np.abs(c[:, 0]) > 2.4) & (np.abs(c[:, 0]) < 6) & (c[:, 2] > -1.5) & (c[:, 2] < 4.5)
    cand = np.where(ok)[0]
    best = None
    for i in rng.permutation(cand)[:400]:
        cam = c[i] + n[i] * 0.5
        if ch.sample(cam[None])[0] < -0.35 and ch.sample((c[i] + n[i] * 0.25)[None])[0] < -0.1:
            best = i
            break
    if best is not None:
        look = c[best]
        cams["rock_close"] = dict(pos=[round(float(x), 3) for x in c[best] + n[best] * 0.5], look=[round(float(x), 3) for x in look], fov=70)
    ji = np.where(((info["inc"] >= 3)) & (info["jr"] > 0.03) & (info["pos"][:, 1] > 0.9) & (info["pos"][:, 1] < 3.3))[0]
    ji = ji[np.argsort(-info["jr"][ji])]
    for j in ji[:60]:
        p = info["pos"][j]
        g = ch.grad(p[None])[0]
        cam = p - g * 0.5
        if ch.sample(cam[None])[0] < -0.3 and abs(g[1]) < 0.97:
            cams["rib_close"] = dict(pos=[round(float(x), 3) for x in cam], look=[round(float(x), 3) for x in p], fov=70)
            break
    return cams


# ---- baking ----------------------------------------------------------------------------------------------------------------------
def raster(uv, tris, S):
    tid = -np.ones((S, S), np.int32)
    bary = np.zeros((S, S, 3), np.float32)
    px = uv * S
    for f, (a, b, c) in enumerate(tris):
        pa, pb, pc = px[a], px[b], px[c]
        x0, x1 = int(np.floor(min(pa[0], pb[0], pc[0]) - 0.5)), int(np.ceil(max(pa[0], pb[0], pc[0]) - 0.5))
        y0, y1 = int(np.floor(min(pa[1], pb[1], pc[1]) - 0.5)), int(np.ceil(max(pa[1], pb[1], pc[1]) - 0.5))
        x0, y0, x1, y1 = max(x0, 0), max(y0, 0), min(x1, S - 1), min(y1, S - 1)
        if x1 < x0 or y1 < y0:
            continue
        xs, ys = np.meshgrid(np.arange(x0, x1 + 1) + 0.5, np.arange(y0, y1 + 1) + 0.5)
        den = (pb[1] - pc[1]) * (pa[0] - pc[0]) + (pc[0] - pb[0]) * (pa[1] - pc[1])
        if abs(den) < 1e-12:
            continue
        l0 = ((pb[1] - pc[1]) * (xs - pc[0]) + (pc[0] - pb[0]) * (ys - pc[1])) / den
        l1 = ((pc[1] - pa[1]) * (xs - pc[0]) + (pa[0] - pc[0]) * (ys - pc[1])) / den
        l2 = 1 - l0 - l1
        m = (l0 >= -1e-4) & (l1 >= -1e-4) & (l2 >= -1e-4)
        if not m.any():
            continue
        yy, xx = np.nonzero(m)
        tid[yy + y0, xx + x0] = f
        bary[yy + y0, xx + x0] = np.stack([l0[m], l1[m], l2[m]], 1)
    return tid, bary


def dilate(img, valid, extra=0):
    """Fill invalid texels with the nearest valid texel (padding for filtering and mips)."""
    _, (iy, ix) = ndimage.distance_transform_edt(~valid, return_indices=True)
    return img[iy, ix]


class RockField:
    def __init__(self, ch, seed=17, log=log):
        self.ch = ch
        nb = ch.N[0] / np.linalg.norm(ch.N[0])
        a = np.cross(nb, [0.3, 0.1, 0.95]); a /= np.linalg.norm(a)
        b = np.cross(nb, a)
        self.nb, self.e1, self.e2 = nb, a, b
        t = time.time()
        self.sh = tx.Solid(tx.swift_hohenberg_3d(n=128, wavelength_vox=12.0, r=0.35, steps=240, seed=seed, log=log), vox=0.0125, M=np.array([nb, a / 2.2, b / 2.2]))
        log(f"  Swift-Hohenberg 128^3 ({time.time() - t:.0f}s)")
        self.fb = tx.Solid(tx.band_noise_3d(128, 8.0, 40.0, seed=seed + 1), vox=0.0125)
        self.st = tx.Strata(seed=seed + 2)
        # plain gain: zero on the screen wall and ~1.2 m around the screen, full beyond ~3.6 m (same distance as the geometry's amplitude mask)
        self.rng = np.random.default_rng(seed)

    def plain_gain(self, p):
        dx = np.maximum(np.abs(p[:, 0]) - 3.5, 0)
        dy = np.maximum(np.maximum(-0.5 - p[:, 1], p[:, 1] - 4.6), 0)
        dz = np.maximum(p[:, 2] + 6.0, 0)
        return sstep(1.2, 3.6, np.sqrt(dx * dx + dy * dy + dz * dz))

    def components(self, p, N):
        p = p.astype(np.float64)
        t = p @ self.nb
        F0, gF0 = self.fb.value_grad(p, 0.25, 3.0)
        t = t + 0.12 * F0
        s = self.st.at(t)
        vA, gA = self.sh.value_grad(p, 1.0, 0.0)
        vB, gB = self.sh.value_grad(p, 1.9, 41.0)
        F1, gF1 = self.fb.value_grad(p, 1.0, 11.0)
        F2, gF2 = self.fb.value_grad(p, 3.5, 53.0)
        F3 = self.fb.value(p, 9.0, 97.0)
        vein = sstep(0.62, 1.0, vA)
        dvein = np.where((vA > 0.62) & (vA < 1.0), 6 * ((vA - 0.62) / 0.38) * (1 - (vA - 0.62) / 0.38) / 0.38, 0)[:, None] * gA
        vein2 = sstep(0.75, 1.1, vB)
        seam = sstep(-0.7, -1.1, vA)  # dark seams
        a = p @ self.e1
        bq = p @ self.e2
        q = tx.quasi_field(a, bq, 0.045)
        xt = sstep(0.38, 0.62, q) * sstep(0.45, 0.8, s["xtal"])
        hg = 0.005 * gF1 + 0.0012 * gF2
        hg_layer = 0.0022 * s["dhard"][:, None] * self.nb[None]
        hg_vein = 0.0012 * dvein
        # cavity ambient occlusion from the signed distance field along the normal (open wall -> 1)
        occ = 0.0
        for d, wgt in ((0.08, 0.35), (0.2, 0.3), (0.45, 0.2), (0.9, 0.15)):
            fd = self.ch.sample(p + N * d)
            occ = occ + wgt * np.clip(1 - (-fd) / d, 0, 1)
        return dict(tone=s["tone"], tint=s["tint"], hard=s["hard"], vein=vein, vein2=vein2, seam=seam, xt=xt, F1=F1, F2=F2, F3=F3, hg=hg, hg_layer=hg_layer,
                    hg_vein=hg_vein, ao=1 - 0.9 * occ, pg=self.plain_gain(p))


STYLE = {
    # base grey (sRGB 0..255), tone amp, vein gain, tint gain, relief scale, crystal gain, normal strength
    "A": dict(base=60.0, amp=20.0, vein=26.0, vein2=9.0, seam=-10.0, tint=0.10, relief=1.0, xtal=34.0, grain=5.0),
    "C": dict(base=43.0, amp=8.5, vein=10.0, vein2=3.5, seam=-4.0, tint=0.04, relief=0.55, xtal=14.0, grain=2.2),
}


def compose_rock(comp, N, T, style, S):
    """Texel components -> (albedo sRGB uint8 (n,3), normal uint8 (n,3), orm uint8 (n,3))."""
    g = comp["pg"]
    sty = STYLE[style]
    lum = sty["base"] + g * (sty["amp"] * (0.55 * comp["tone"] + 0.16 * comp["F2"] + 0.10 * comp["F1"]) + sty["vein"] * comp["vein"] * (0.8 + 0.3 * comp["tone"])
                              + sty["vein2"] * comp["vein2"] + sty["seam"] * comp["seam"] + sty["xtal"] * comp["xt"] + sty["grain"] * comp["F3"])
    tint = g * sty["tint"] * comp["tint"]
    rgb = np.stack([lum * (0.97 + 0.5 * tint), lum * (0.985 + 0.0 * tint), lum * (1.02 - 0.5 * tint)], 1)
    rgb = np.clip(rgb, 4, 235)
    rough = np.clip(0.84 - 0.10 * g * comp["vein"] - 0.07 * g * comp["hard"] - 0.5 * g * comp["xt"] + 0.04 * comp["F2"] * g, 0.25, 0.95)
    ao = np.clip(comp["ao"], 0, 1)
    orm = np.stack([ao * 255, rough * 255, np.zeros_like(rough)], 1)
    gr = g[:, None] * sty["relief"] * (comp["hg"] + comp["hg_layer"] + comp["hg_vein"])
    gt = gr - (gr * N).sum(1)[:, None] * N
    n2 = N - gt
    n2 /= np.linalg.norm(n2, axis=1)[:, None]
    B = np.cross(N, T)
    nts = np.stack([(n2 * T).sum(1), (n2 * B).sum(1), (n2 * N).sum(1)], 1)
    nts /= np.linalg.norm(nts, axis=1)[:, None]
    return rgb.astype(np.float32), ((nts * 0.5 + 0.5) * 255).clip(0, 255).astype(np.float32), orm.astype(np.float32)


def bake_rock(ch, rock, log=log):
    t0 = time.time()
    S = ATLAS
    tid, bary = raster(rock["uv"], rock["idx"], S)
    valid = tid >= 0
    log(f"  raster {S}^2: {valid.mean() * 100:.1f}% of texels covered ({time.time() - t0:.0f}s)")
    iy, ix = np.nonzero(valid)
    f = tid[iy, ix]
    b = bary[iy, ix].astype(np.float64)
    tri = rock["idx"][f]

    def interp(a):
        return np.einsum("nk,nkc->nc", b, a[tri])
    p, N, T = interp(rock["pos"]), interp(rock["nrm"]), interp(rock["tan"][:, :3])
    N /= np.linalg.norm(N, axis=1)[:, None]
    T = T - (T * N).sum(1)[:, None] * N
    T /= np.maximum(np.linalg.norm(T, axis=1), 1e-9)[:, None]
    rf = RockField(ch, log=log)
    outs = {s: [np.zeros((S, S, 3), np.float32) for _ in range(3)] for s in STYLE}
    n = len(p)
    for s0 in range(0, n, 300000):
        sl = slice(s0, s0 + 300000)
        comp = rf.components(p[sl], N[sl])
        for sname in STYLE:
            alb, nrm, orm = compose_rock(comp, N[sl], T[sl], sname, S)
            for arr, val in zip(outs[sname], (alb, nrm, orm)):
                arr[iy[sl], ix[sl]] = val
        log(f"    baked {min(s0 + 300000, n)}/{n} texels ({time.time() - t0:.0f}s)")
    res = {}
    for sname, arrs in outs.items():
        res[sname] = [dilate(a, valid).clip(0, 255).astype(np.uint8) for a in arrs]
    return res


def bake_ribs(log=log):
    n = 56
    h = tx.gray_scott_2d(n, f=0.046, k=0.063, steps=7000, seed=5, log=log)
    hh = tx.upsample_periodic(h, RIB_TEX)
    hh = (hh - hh.min()) / (hh.max() - hh.min())
    row = (np.arange(RIB_TEX)[:, None] / RIB_TEX) * np.ones((1, RIB_TEX))
    m = sstep(0.30, 0.55, hh)
    band = 0.5 + 0.5 * np.cos(2 * np.pi * (2 * row + 0.45 * hh))
    lum = 66 + 30 * m + 10 * band - 8 * (1 - m) * band
    rgb = np.stack([lum * 1.04, lum * 1.07, lum * 0.95], 2)
    rgb[..., 1] += 6 * (1 - m)
    rgb[..., 2] += 7 * (1 - m)
    alb = rgb.clip(0, 255).astype(np.uint8)
    gy, gx = np.gradient(hh)
    k = 24.0 * (1024.0 / RIB_TEX)
    nx, ny = -k * gx, k * gy  # n = (-d/dcol, +d/drow (image up = -row... see glb3 notes), 1); rows grow downward and V grows with row
    nz = np.ones_like(nx)
    nn = np.sqrt(nx * nx + ny * ny + nz * nz)
    nrm = (np.stack([nx / nn, ny / nn, nz / nn], 2) * 0.5 + 0.5) * 255
    rough = 0.62 + 0.2 * (1 - m) - 0.08 * band
    orm = np.stack([np.full_like(rough, 255), rough * 255, np.zeros_like(rough)], 2)
    emis = sstep(0.80, 0.97, hh)
    return dict(albedo=alb, normal=nrm.clip(0, 255).astype(np.uint8), orm=orm.clip(0, 255).astype(np.uint8), emissive=(emis * 255).astype(np.uint8), gs=h)


def bake_floor(log=log):
    n = FLOOR_TEX
    x0, x1, z0, z1 = FLOOR_BOX
    xs = x0 + (np.arange(n) + 0.5) / n * (x1 - x0)
    zs = z0 + (np.arange(n) + 0.5) / n * (z1 - z0)
    X, Z = np.meshgrid(xs, zs)  # rows follow v (z), columns u (x)
    fb = tx.Solid(tx.band_noise_3d(128, 8.0, 40.0, seed=91), vox=0.0125)
    pts = np.stack([X.ravel(), np.zeros(X.size), Z.ravel()], 1)
    f1 = fb.value(pts, 0.11, 5.0).reshape(n, n)
    f2 = fb.value(pts, 0.5, 17.0).reshape(n, n)
    f3 = fb.value(pts, 3.0, 29.0).reshape(n, n)
    pud = sstep(-0.05, 0.45, f1 + 0.15 * f2)  # puddle-like patches (about 35 % of the floor)
    rough = np.where(pud > 0.5, 0.035 + 0.025 * (f3 * 0.5 + 0.5), 0.20 + 0.09 * f2 + 0.04 * f3)
    rough = (1 - pud) * (0.20 + 0.09 * f2 + 0.04 * f3) + pud * (0.035 + 0.02 * (f3 * 0.5 + 0.5))
    lum = 25 - 9 * pud + 1.8 * f3 * (1 - pud)
    rgb = np.stack([lum * 0.98, lum * 1.0, lum * 1.06], 2).clip(0, 255).astype(np.uint8)
    orm = np.stack([np.full_like(rough, 255), np.clip(rough, 0.02, 1) * 255, np.zeros_like(rough)], 2).astype(np.uint8)
    return dict(albedo=rgb, orm=orm, wet_fraction=float(pud.mean()))


# ---- assembly --------------------------------------------------------------------------------------------------------------------
def resize(a, s):
    from PIL import Image
    return np.asarray(Image.fromarray(a).resize((s, s), Image.LANCZOS))


def make_glb(path, variant, geo, tex, viewer=False, rock_style="A", emissive=True):
    rock, floor, tube, blob = geo["rock"], geo["floor"], geo["tube"], geo["blob"]
    g = Glb3("worlds/grown-theater/grow3.py")
    rk, rb, fl = (1024, 512, 512) if viewer else (ATLAS, RIB_TEX, FLOOR_TEX)
    q_alb, q_nrm = (80, 84) if viewer else (90, 93)

    def img(a, s):
        return a if a.shape[0] == s else resize(a, s)
    rr = tex["rock"][rock_style]
    t_ralb = g.texture(img(rr[0], rk), "jpg", q_alb)
    t_rnrm = g.texture(img(rr[1], rk), "jpg", q_nrm)
    t_rorm = g.texture(img(rr[2], 1024 if not viewer else 512), "jpg", 85)
    rib = tex["rib"]
    t_balb = g.texture(img(rib["albedo"], rb), "jpg", q_alb)
    t_bnrm = g.texture(img(rib["normal"], rb), "jpg", q_nrm)
    t_borm = g.texture(img(rib["orm"], rb), "jpg", 85)
    fl_t = tex["floor"]
    t_falb = g.texture(img(fl_t["albedo"], fl), "jpg", 92)
    t_form = g.texture(img(fl_t["orm"], fl), "jpg", 92)
    m_rock = g.material("Rock", base_tex=t_ralb, normal_tex=t_rnrm, orm_tex=t_rorm, normal_scale=1.0, rough=1.0)
    m_rib = g.material("Rib", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0)
    m_floor = g.material("Floor", base_tex=t_falb, orm_tex=t_form, rough=1.0)
    nodes = []
    nodes.append(("Floor", g.mesh("Floor", floor["pos"], floor["nrm"], floor["idx"], m_floor, uv=floor["uv"], tan=floor["tan"])))
    nodes.append(("Rock", g.mesh("Rock", rock["pos"], rock["nrm"], rock["idx"], m_rock, uv=rock["uv"], tan=rock["tan"])))
    glow = blob["glow_tri"]
    if emissive:
        t_emis = g.texture(img(rib["emissive"], rb), "png")
        m_glow = g.material("RibNodeGlow", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0, emis_tex=t_emis, emis_factor=(0.012, 0.050, 0.044))
        plain_blob = ~glow
    else:
        plain_blob = np.ones(len(glow), bool)

    def cat(a, b, k):
        off = len(a["pos"])
        return {kk: (np.concatenate([a[kk], b[kk]]) if kk != "idx" else np.concatenate([a["idx"], b["idx"] + off])) for kk in a}

    def sub(b, sel):
        ids = b["idx"][sel]
        used, inv = np.unique(ids.reshape(-1), return_inverse=True)
        return {k: (b[k][used] if k != "idx" else inv.reshape(-1, 3)) for k in ("pos", "nrm", "uv", "tan", "col", "idx")}
    tube_all = cat(tube, sub(blob, plain_blob), None)
    nodes.append(("Ribs", g.mesh("Ribs", tube_all["pos"], tube_all["nrm"], tube_all["idx"], m_rib, uv=tube_all["uv"], tan=tube_all["tan"], col=tube_all["col"])))
    if emissive and glow.any():
        gb = sub(blob, glow)
        nodes.append(("RibNodes", g.mesh("RibNodes", gb["pos"], gb["nrm"], gb["idx"], m_glow, uv=gb["uv"], tan=gb["tan"], col=gb["col"])))
    g.build(nodes, screen_light=dict(energy=1.0, range=14.0), extras={"variant": variant, "grown_theater_3": True, "rock_style": rock_style, "emissive": emissive})
    g.env.update(ambient=[0.10, 0.10, 0.11], ambient_energy=1.0)
    size = g.write(path, f"grown-theater-3 {variant}")
    tri_count = int(len(floor["idx"]) + len(rock["idx"]) + len(tube_all["idx"]) + (len(gb["idx"]) if emissive and glow.any() else 0))
    return dict(path=str(path), bytes=size, texture_bytes=g.image_bytes, triangles=tri_count)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--stage", required=True, choices=["geometry", "bake", "glb", "all"])
    ap.add_argument("--out", default="out3")
    ap.add_argument("--only", default="")
    a = ap.parse_args()
    out = Path(a.out)
    (out / "tex").mkdir(parents=True, exist_ok=True)
    from PIL import Image
    t0 = time.time()
    if a.stage in ("geometry", "all"):
        P, C, ch = build_chamber()
        log(f"field done ({time.time() - t0:.0f}s)")
        v, F = ch.mesh(P["shell_tris"], log)
        rock, floor, sst = process_shell(v, F, log)
        G = grow2.build(P, ch, log)
        tube, blob, rst, info = sweep3(G, P)
        pos_rib = np.vstack([tube["pos"], blob["pos"]])
        V = grow2.verify(G, ch, pos_rib, P)
        cams = grow2.pick_cameras(G, ch, pos_rib)
        cams = pick_close_cameras(ch, rock, info, cams)
        log("cameras", cams)
        # bake AO needs the field in the bake stage: save its arrays compactly
        np.savez_compressed(out / "geo.npz", **{f"rock_{k}": v for k, v in rock.items()}, **{f"floor_{k}": v for k, v in floor.items()},
                            **{f"tube_{k}": v for k, v in tube.items()}, **{f"blob_{k}": v for k, v in blob.items()})
        np.savez_compressed(out / "field.npz", fd=ch.fd.astype(np.float16))
        tri = dict(floor=int(len(floor["idx"])), rock=int(len(rock["idx"])), ribs=int(len(tube["idx"]) + len(blob["idx"])))
        tri["total"] = sum(tri.values())
        (out / "geo.json").write_text(json.dumps(dict(shell=sst, ribs=rst, checks=V, cameras=cams, triangles=tri, chamber=C, params={k: (list(x) if isinstance(x, tuple) else x) for k, x in P.items()},
                                                       seconds=round(time.time() - t0, 1)), indent=1, default=str))
        log(f"geometry stage done: {tri} ({time.time() - t0:.0f}s)")
    if a.stage in ("bake", "all"):
        z = np.load(out / "geo.npz")
        rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
        P = dict(grow2.BASE); P.update(grow2.VARIANTS[VARIANT])
        C = dict(chm.CHAMBERS[P["chamber"]]); C["ramp_rise"] = 0.0
        ch = chm.Chamber(C)
        ch.fd = np.load(out / "field.npz")["fd"].astype(np.float32)
        if a.only in ("", "rock"):
            res = bake_rock(ch, rock)
            for s, (alb, nrm, orm) in res.items():
                for nm, arr in (("albedo", alb), ("normal", nrm), ("orm", orm)):
                    Image.fromarray(arr).save(out / "tex" / f"rock{s}_{nm}.png", optimize=False, compress_level=3)
            log(f"rock baked ({time.time() - t0:.0f}s)")
        if a.only in ("", "ribs"):
            rib = bake_ribs()
            for nm in ("albedo", "normal", "orm", "emissive"):
                Image.fromarray(rib[nm]).save(out / "tex" / f"rib_{nm}.png")
            fl = bake_floor()
            for nm in ("albedo", "orm"):
                Image.fromarray(fl[nm]).save(out / "tex" / f"floor_{nm}.png")
            (out / "tex" / "extra.json").write_text(json.dumps(dict(wet_fraction=fl["wet_fraction"])))
    if a.stage in ("glb", "all"):
        z = np.load(out / "geo.npz")
        geo = {n: {k[len(n) + 1:]: z[k] for k in z.files if k.startswith(n + "_")} for n in ("rock", "floor", "tube", "blob")}
        L = lambda n: np.asarray(Image.open(out / "tex" / n))
        tex = dict(rock={s: [L(f"rock{s}_albedo.png"), L(f"rock{s}_normal.png"), L(f"rock{s}_orm.png")] for s in STYLE},
                   rib={k: L(f"rib_{k}.png") for k in ("albedo", "normal", "orm", "emissive")}, floor={k: L(f"floor_{k}.png") for k in ("albedo", "orm")})
        V = {"A": dict(rock_style="A", emissive=True), "B": dict(rock_style="A", emissive=False), "C": dict(rock_style="C", emissive=True)}
        res = {}
        for name, kw in V.items():
            for viewer in (False, True):
                d = out / ("glb3" if viewer else "glb3-full")
                d.mkdir(exist_ok=True)
                res[f"{name}{'-viewer' if viewer else ''}"] = make_glb(d / f"{name}-{'theater-' + dict(A='full', B='noemissive', C='quiet')[name]}.glb", name, geo, tex, viewer, **kw)
                log(name, viewer, res[f"{name}{'-viewer' if viewer else ''}"])
        (out / "glb3.json").write_text(json.dumps(res, indent=1))
    log(f"stage {a.stage} done in {time.time() - t0:.0f}s")


if __name__ == "__main__":
    main()
