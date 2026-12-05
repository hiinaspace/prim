#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Grown theater, iteration 4: crisp joint-plane rock, tiling micro-detail, structured floor, back-wall glow. Same chamber (T2) and ribs as iteration 3.

  uv run worlds/grown-theater/grow4.py --stage geometry --out OUT     # coarse chamber + ribs (as iteration 3), fine shell, snap, decimate, atlas
  uv run worlds/grown-theater/grow4.py --stage bake --out OUT         # macro atlas, floor, rib textures, detail tiles
  uv run worlds/grown-theater/grow4.py --stage glb --out OUT          # glb4 variants (full and viewer copies)
  uv run worlds/grown-theater/grow4.py --stage facets --glb PATH      # joint-plane facet measurement of an existing glb (iteration 3 "before")
"""
import argparse, json, sys, time
from pathlib import Path
import numpy as np
from scipy import ndimage

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import grow2
import grow3 as g3
import textures3 as tx
import shell4

H_FINE = 0.03
SHELL_TRIS = 42000  # rock budget (iteration 3: 39,651)
FACET_DEG = 3.0
# the iteration-3 cameras, kept so before/after stills show the same spot
CAMS = {"corner": dict(pos=[2.5, 1.7, 3.5], look=[0.0, 1.5, -4.0], fov=75),
        "rock_close": dict(pos=[-2.801, 1.389, 0.948], look=[-3.272, 1.4, 0.781], fov=70),
        "rib_close": dict(pos=[-1.95, 3.126, 5.135], look=[-1.622, 3.0, 5.491], fov=70)}


def log(*a):
    print(*a, flush=True)


# ---- fine shell -----------------------------------------------------------------------------------------------------------------
def fine_shell(C, chips, log=log, h=H_FINE):
    from skimage.measure import marching_cubes
    t0 = time.time()
    ch = chm.Chamber(C, h=h)
    ch.field(log, chips=chips, redistance=False)
    log(f"  fine field {ch.shape} ({time.time() - t0:.0f}s)")
    v, F, _, _ = marching_cubes(ch.f, 0.0, spacing=(h, h, h))
    v = v.astype(np.float64) + chm.GRID_LO
    F = F.astype(np.int64)
    log(f"  marching cubes {h * 100:.0f} cm: {len(F)} triangles ({time.time() - t0:.0f}s)")
    # orient toward the cavity (decreasing f)
    n, a = shell4.face_normals(v, F)
    c = v[F].mean(1)
    sub = slice(None, None, max(1, len(c) // 3000))
    e = 0.5 * h
    g = np.zeros((len(c[sub]), 3))
    gi = lambda p: ndimage.map_coordinates(ch.f, ((p - chm.GRID_LO) / h).T, order=1, mode="nearest")
    for i in range(3):
        d = np.zeros(3); d[i] = e
        g[:, i] = gi(c[sub] + d) - gi(c[sub] - d)
    if np.sign((n[sub] * g).sum(1)).mean() > 0:
        F = F[:, ::-1]
    F = np.ascontiguousarray(F)
    return ch, v, F


def snapped_shell(C, chips, log=log):
    ch, v, F = fine_shell(C, chips, log)
    before = shell4.facet_report(v, F, ch.N, FACET_DEG)
    v2, F2, info = shell4.snap_safe(v, F, ch, H_FINE, log)
    return ch, v, v2, F2, before, info


def build_shell(C, chips, log=log):
    ch, v, v2, F2, before, info = snapped_shell(C, chips, log)
    snapped_report = shell4.facet_report(v2, F2, ch.N, FACET_DEG)
    log(f"  after snap: {snapped_report['joint_tris']}/{snapped_report['tris']} joint-plane triangles ({info})")
    v4, F4 = shell4.simplify(v2, F2, SHELL_TRIS + 400, log)
    rep = shell4.facet_report(v4, F4, ch.N, FACET_DEG)
    return ch, v4, F4, dict(mc=before, snapped_mc=snapped_report, snap=info, final=rep)


# ---- shell -> rock/floor with UV0 atlas, UV1 detail mapping, split normals ------------------------------------------------------
def frame_for(n):
    """Tangent frame for a mapping normal n: T horizontal in the plane, B = n x T (image-up direction)."""
    up = np.array([0.0, 1.0, 0.0])
    T = np.cross(up, n)
    if np.linalg.norm(T) < 1e-3:
        T = np.array([1.0, 0.0, 0.0])
    T = T / np.linalg.norm(T)
    return T, np.cross(n, T)


def smooth_corner_normals4(pv, fn, area, cls, nV, thr_deg):
    """As grow3.smooth_corner_normals, but faces only join when they share a class: facets on the same joint plane (exactly coplanar) stay flat,
    curved faces (class -1) smooth within thr_deg of each other, and the two kinds never mix."""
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
        f0 = fid[s:s + 60000]
        g = inc[pvf[s:s + 60000]]
        ok = g >= 0
        g0 = np.where(ok, g, 0)
        gn = fn[g0]
        cosang = (gn * fn[f0][:, None, :]).sum(-1)
        same = cls[g0] == cls[f0][:, None]
        w = ok & same & ((cls[f0][:, None] >= 0) | (cosang > cth))
        out[s:s + 60000] = (w[..., None] * area[g0][..., None] * gn).sum(1)
    out /= np.maximum(np.linalg.norm(out, axis=1), 1e-12)[:, None]
    return out.reshape(F, 3, 3)


def process_shell4(v, F, ch, atlas_res=2048, smooth_deg=30.0, log=log):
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
    fpos = v[fv_ids].copy()
    fpos[:, 1] = 0.0
    x0, x1, z0, z1 = FLOOR_BOX
    fuv = np.stack([(fpos[:, 0] - x0) / (x1 - x0), (fpos[:, 2] - z0) / (z1 - z0)], 1)
    floor = dict(pos=fpos, nrm=np.tile([0.0, 1.0, 0.0], (len(fpos), 1)), uv=fuv, uv1=fpos[:, [0, 2]] / FLOOR_TILE, idx=inv.reshape(-1, 3),
                 tan=np.tile([1.0, 0.0, 0.0, 1.0], (len(fpos), 1)))
    # rock
    import xatlas
    Fr = F[~isfloor]
    nr = n[~isfloor]
    rid, rinv = np.unique(Fr.reshape(-1), return_inverse=True)
    rpos = v[rid].astype(np.float32)
    rF = rinv.reshape(-1, 3).astype(np.uint32)
    t0 = time.time()
    tpu = 70.0
    while True:
        atlas = xatlas.Atlas()
        atlas.add_mesh(rpos, rF)
        co = xatlas.ChartOptions()
        po = xatlas.PackOptions()
        po.resolution = atlas_res
        po.texels_per_unit = tpu
        po.padding = 4
        po.bruteForce = False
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
    # classes and detail mappings per face
    c = np.abs(fn @ ch.N.T)
    kbest = c.argmax(1)
    planar = c.max(1) > np.cos(np.radians(FACET_DEG))
    sgn = np.where((fn * ch.N[kbest]).sum(1) < 0, -1, 1)
    axis = np.abs(fn).argmax(1)
    asgn = np.where(fn[np.arange(len(fn)), axis] < 0, -1, 1)
    # mapping id: 0..5 joint plane (k, sign); 6..11 world axis (axis, sign)
    mapid = np.where(planar, kbest * 2 + (sgn < 0), 6 + axis * 2 + (asgn < 0))
    cls = np.where(planar, kbest * 2 + (sgn < 0), -1)
    frames = []
    for m in range(12):
        if m < 6:
            nn = ch.N[m // 2] * (-1 if m % 2 else 1)
        else:
            nn = np.eye(3)[(m - 6) // 2] * (-1 if m % 2 else 1)
        T, B = frame_for(nn)
        frames.append((T, B))
    FT = np.array([f[0] for f in frames])
    FB = np.array([f[1] for f in frames])
    pv = vmapping[idx].astype(np.int64)
    cn = smooth_corner_normals4(pv, fn, fa, cls, len(rpos), smooth_deg)
    # detail UV1 per corner: u = p.T / L, v = -p.B / L (so +B is image-up and the tangent-space frame is (T, B, N) right-handed)
    ctri = t3  # (F,3,3)
    u1 = np.einsum("fcj,fj->fc", ctri, FT[mapid]) / DETAIL_TILE
    v1 = -np.einsum("fcj,fj->fc", ctri, FB[mapid]) / DETAIL_TILE
    uv1 = np.stack([u1, v1], 2)  # (F,3,2)
    # merge corners: same atlas vertex, same normal, same mapping
    key = np.concatenate([idx.reshape(-1, 1), np.round(cn.reshape(-1, 3) * 400).astype(np.int64), np.repeat(mapid, 3)[:, None]], 1)
    uk, first, inv2 = np.unique(key, axis=0, return_index=True, return_inverse=True)
    inv2 = inv2.reshape(-1)
    vpos = P3[uk[:, 0]]
    vuv = uvs[uk[:, 0]]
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
    rep = shell4.facet_report(P3, idx, ch.N, FACET_DEG)
    stats = dict(rock_tris=int(len(rock["idx"])), rock_verts=int(len(vpos)), floor_tris=int(len(floor["idx"])), charts=int(atlas.chart_count),
                 atlas=[int(atlas.width), int(atlas.height)], utilization=float(np.atleast_1d(atlas.utilization)[0]), texels_per_m=float(atlas.texels_per_unit),
                 area_m2=float(fa.sum()), facets=rep, planar_face_frac=float(planar.mean()))
    log(f"  rock: {stats['rock_tris']} tris, {stats['rock_verts']} vertices, charts {stats['charts']}, texels/m {stats['texels_per_m']:.1f}, "
        f"joint-plane facets {rep['joint_tris']}/{rep['tris']}")
    return rock, floor, stats


FLOOR_BOX = (-5.5, 5.5, -6.05, 6.05)  # x0 x1 z0 z1 for the floor macro UV (the real floor spans x +-5.3 at the back)
FLOOR_TILE = 1.0  # UV1 of the floor and rock are stored in metres; the glb stage divides by the tile size
DETAIL_TILE = 1.0


def geometry(out):
    t0 = time.time()
    P, C, ch0 = g3.build_chamber(log)
    chips = list(ch0.chip_spec)
    log(f"coarse field done ({time.time() - t0:.0f}s), {len(chips)} chips")
    G = grow2.build(P, ch0, log)
    tube, blob, rst, info = g3.sweep3(G, P)
    pos_rib = np.vstack([tube["pos"], blob["pos"]])
    Vv = grow2.verify(G, ch0, pos_rib, P)
    log(f"ribs: tube {len(tube['idx'])} + blob {len(blob['idx'])} triangles (iteration 3: 56,440 total)")
    ch1, v, F, srep = build_shell(C, chips, log)
    # ribs against the new surface: how many rib vertices are inside the rock of the new shell
    rock, floor, sst = process_shell4(v, F, ch1, log=log)
    sst["shell_report"] = srep
    # rib vertices vs the fine field (inside rock = f > 0)
    f = ch1.f
    g = (pos_rib - chm.GRID_LO) / H_FINE
    fv = ndimage.map_coordinates(f, g.T, order=1, mode="nearest")
    sst["rib_vertices_in_rock"] = int((fv > 0).sum())
    sst["rib_vertices"] = int(len(pos_rib))
    sst["rib_vertices_in_rock_gt3cm"] = int((fv > 0.03).sum())
    log(f"  rib vertices inside the new rock: {sst['rib_vertices_in_rock']} of {len(pos_rib)} (deeper than 3 cm: {sst['rib_vertices_in_rock_gt3cm']})")
    # AO needs the signed distance near the surface at the bake: keep a coarse field from the fine one
    fd = ch0.fd
    np.savez_compressed(out / "geo.npz", **{f"rock_{k}": v for k, v in rock.items()}, **{f"floor_{k}": v for k, v in floor.items()},
                        **{f"tube_{k}": v for k, v in tube.items()}, **{f"blob_{k}": v for k, v in blob.items()})
    np.savez_compressed(out / "field.npz", fd=fd.astype(np.float16))
    tri = dict(floor=int(len(floor["idx"])), rock=int(len(rock["idx"])), ribs=int(len(tube["idx"]) + len(blob["idx"])))
    tri["total"] = sum(tri.values())
    (out / "geo.json").write_text(json.dumps(dict(shell=sst, ribs=rst, checks=Vv, cameras=CAMS, triangles=tri, joint_normals=ch1.N.tolist(),
                                                   chamber=C, seconds=round(time.time() - t0, 1)), indent=1, default=str))
    log(f"geometry stage done: {tri} ({time.time() - t0:.0f}s)")


# ---- bake: macro atlases (low frequency only; the fine detail is the tiling tiles) ---------------------------------------------------
ROCK_ATLAS = 2048
FLOOR_ATLAS = 2048
RIB_TEX = 1024
TEAL = np.array([0.10, 1.0, 0.85])
MAGENTA = np.array([0.80, 0.25, 1.0])


def sstep(a, b, x):
    return g3.sstep(a, b, x)


def zgate(z):
    """Emissive density by depth: zero for z < -2 (the third of the room nearest the screen), growing toward the back wall (z = +6)."""
    return sstep(-2.0, 3.0, z) ** 1.5


def crease_terms(ch, p, sig=0.014):
    """Distances (in joint-coordinate metres) from each point to the nearest cavity plane of each joint set, sorted. On a planar facet the smallest
    is ~0 (its own plane), the second is the distance to the nearest crease line, the third to the nearest corner."""
    t = p @ ch.N.T
    d = np.zeros((len(p), 3))
    for k in range(3):
        cand = np.sort(np.concatenate([ch.bounds[k] - INFL, ch.bounds[k] + INFL]))
        i = np.clip(np.searchsorted(cand, t[:, k]), 1, len(cand) - 1)
        d[:, k] = np.minimum(np.abs(t[:, k] - cand[i - 1]), np.abs(cand[i] - t[:, k]))
    d.sort(axis=1)
    on = np.exp(-(d[:, 0] / 0.02) ** 2)
    line = on * np.exp(-(d[:, 1] / sig) ** 2)
    node = on * np.exp(-(d[:, 1] / 0.03) ** 2) * np.exp(-(d[:, 2] / 0.035) ** 2)
    return line, node


INFL = 0.03


def bake_rock4(ch, rock, log=log):
    t0 = time.time()
    S = ROCK_ATLAS
    tid, bary = g3.raster(rock["uv"], rock["idx"], S)
    valid = tid >= 0
    iy, ix = np.nonzero(valid)
    f = tid[iy, ix]
    b = bary[iy, ix].astype(np.float64)
    tri = rock["idx"][f]
    interp = lambda a: np.einsum("nk,nkc->nc", b, a[tri])
    p, N = interp(rock["pos"]), interp(rock["nrm"])
    N /= np.linalg.norm(N, axis=1)[:, None]
    log(f"  raster {S}^2: {valid.mean() * 100:.1f}% covered ({time.time() - t0:.0f}s)")
    rf = g3.RockField(ch, log=log)
    albedo = np.zeros((S, S, 3), np.float32)
    orm = np.zeros((S, S, 3), np.float32)
    emis = np.zeros((S, S, 3), np.float32)
    n = len(p)
    st = 0
    for s0 in range(0, n, 300000):
        sl = slice(s0, s0 + 300000)
        c = rf.components(p[sl], N[sl])
        pp = p[sl]
        g = c["pg"]
        # strata: stronger tone steps and a visible warm/cool drift per bed; veins and seams from the Swift-Hohenberg field
        lum = 56.0 + g * (34.0 * (0.62 * c["tone"] + 0.12 * c["F2"]) + 26.0 * c["vein"] * (0.8 + 0.3 * c["tone"]) + 9.0 * c["vein2"] - 12.0 * c["seam"]
                          + 5.0 * c["F1"])
        tint = g * 0.15 * c["tint"]
        rgb = np.stack([lum * (0.97 + 0.5 * tint), lum * (0.985), lum * (1.025 - 0.5 * tint)], 1).clip(4, 235)
        xb = rf.st.at(pp @ rf.nb)["xtal"]  # crystal-bearing beds: smoother (shinier) rock
        rough = np.clip(0.80 - 0.10 * g * c["vein"] - 0.07 * g * c["hard"] - 0.30 * g * xb, 0.25, 0.95)
        albedo[iy[sl], ix[sl]] = rgb
        orm[iy[sl], ix[sl]] = np.stack([np.clip(c["ao"], 0, 1) * 255, rough * 255, np.zeros_like(rough)], 1)
        # emissive: dashed crease lines and corner nodes on the joint planes, gated by depth
        line, node = crease_terms(ch, pp)
        dash = sstep(0.15, 0.45, rf.fb.value(pp, 1.0, 71.0) + 0.5 * c["F1"]) * (0.55 + 0.45 * sstep(-0.2, 0.5, c["F2"]))
        zg = zgate(pp[:, 2]) * (c["pg"] > 0.5)
        inten = (0.85 * line * dash + 1.0 * node * sstep(0.0, 0.35, rf.fb.value(pp, 2.0, 83.0) + 0.3)) * zg
        mg = sstep(0.55, 0.85, rf.fb.value(pp, 0.7, 29.0))[:, None]
        col = TEAL[None] * (1 - 0.8 * mg) + MAGENTA[None] * 0.8 * mg
        emis[iy[sl], ix[sl]] = np.clip(inten, 0, 1)[:, None] * col * 255
        log(f"    baked {min(s0 + 300000, n)}/{n} texels ({time.time() - t0:.0f}s)")
    alb = g3.dilate(albedo, valid).clip(0, 255).astype(np.uint8)
    om = g3.dilate(orm, valid).clip(0, 255).astype(np.uint8)
    em = np.where(valid[..., None], emis, 0).clip(0, 255).astype(np.uint8)
    return dict(albedo=alb, orm=om, emissive=em, emissive_texel_frac=float((em.max(2) > 40)[valid].mean()))


def bake_floor4(ch, log=log):
    """Polished cut stone: 1.2 x 0.6 m slabs in running bond (hairline joints), per-slab tone and roughness, long veins along the strata strike with a
    per-slab offset. Low frequency only (about 186 texels/m); the 1 m detail tile adds the fine voronoi grain."""
    S = FLOOR_ATLAS
    x0, x1, z0, z1 = FLOOR_BOX
    xs = x0 + (np.arange(S) + 0.5) / S * (x1 - x0)
    zs = z0 + (np.arange(S) + 0.5) / S * (z1 - z0)
    X, Z = np.meshgrid(xs, zs)
    rng = np.random.default_rng(31)
    SL, SW = 1.2, 0.6
    row = np.floor((Z - z0) / SW).astype(int)
    off = (rng.random(64) * SL)[row % 64]
    col = np.floor((X - x0 + off) / SL).astype(int)
    sid = (row * 131 + col * 17) % 1021
    tone_s = np.random.default_rng(5).normal(size=1024)[sid]
    rgh_s = np.random.default_rng(6).random(1024)[sid]
    uu = (X - x0 + off) / SL % 1.0
    vv = (Z - z0) / SW % 1.0
    ed = np.minimum(np.minimum(uu * SL, (1 - uu) * SL), np.minimum(vv * SW, (1 - vv) * SW))
    joint = np.exp(-(ed / 0.0045) ** 2)
    nb = ch.N[0] / np.linalg.norm(ch.N[0])
    hb = np.array([nb[0], nb[2]])
    hb /= max(np.linalg.norm(hb), 1e-6)
    tf = X * hb[0] + Z * hb[1]  # across the strike; veins are lines of constant tf
    fb = tx.Solid(tx.band_noise_3d(128, 8.0, 40.0, seed=91), vox=0.0125)
    pts = np.stack([X.ravel(), np.zeros(X.size), Z.ravel()], 1)
    wob = fb.value(pts, 0.35, 5.0).reshape(S, S) * 0.05
    r1 = np.random.default_rng(12)
    freqs = r1.uniform(0.45, 1.6, 5); ph = r1.uniform(0, 6.28, 5)
    n1 = sum(np.sin(2 * np.pi * f * (tf + wob + 0.35 * (tone_s * 0.0 + (rgh_s - 0.5))) + p_) for f, p_ in zip(freqs, ph)) / 2.2
    gate = sstep(0.0, 0.4, fb.value(pts, 0.5, 17.0).reshape(S, S))  # veins appear in patches
    vein = np.exp(-(n1 / 0.045) ** 2) * gate
    fine = np.exp(-(np.sin(2 * np.pi * (tf * 3.3 + wob * 3 + rgh_s)) / 0.1) ** 2) * 0.35 * gate  # capillaries
    lowf = fb.value(pts, 3.0, 29.0).reshape(S, S)
    lum = 27 + 3.0 * tone_s + 2.0 * lowf + 70 * vein + 22 * fine - 11 * joint
    rgb = np.stack([lum * 0.97, lum * 1.0, lum * 1.08], 2).clip(0, 255).astype(np.uint8)
    rough = 0.05 + 0.06 * rgh_s - 0.015 * vein + 0.25 * joint
    orm = np.stack([np.full_like(rough, 255), np.clip(rough, 0.02, 1) * 255, np.zeros_like(rough)], 2).astype(np.uint8)
    return dict(albedo=rgb, orm=orm, strike=[float(-hb[1]), float(hb[0])], rough_mean=float(rough.mean()), vein_frac=float((vein > 0.3).mean()))


def bake_ribs4(log=log):
    rib = g3.bake_ribs(log)
    hh = tx.upsample_periodic(rib["gs"], RIB_TEX)
    hh = (hh - hh.min()) / (hh.max() - hh.min())
    inten = sstep(0.74, 0.92, hh)  # the Gray-Scott spots, more of them than iteration 3's 0.80..0.97
    rib["emissive"] = (inten[..., None] * TEAL[None, None] * 255).clip(0, 255).astype(np.uint8)
    rib["emissive_frac"] = float((inten > 0.3).mean())
    return rib


def bake(out):
    from PIL import Image
    t0 = time.time()
    (out / "tex").mkdir(exist_ok=True)
    z = np.load(out / "geo.npz")
    rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
    P = dict(grow2.BASE); P.update(grow2.VARIANTS[g3.VARIANT])
    C = dict(chm.CHAMBERS[P["chamber"]]); C["ramp_rise"] = 0.0
    ch = chm.Chamber(C)
    ch.fd = np.load(out / "field.npz")["fd"].astype(np.float32)
    meta = {}
    r = bake_rock4(ch, rock, log)
    for nm in ("albedo", "orm", "emissive"):
        Image.fromarray(r[nm]).save(out / "tex" / f"rock_{nm}.png", compress_level=3)
    meta["rock_emissive_texel_frac"] = r["emissive_texel_frac"]
    log(f"rock baked ({time.time() - t0:.0f}s)")
    fl = bake_floor4(ch, log)
    for nm in ("albedo", "orm"):
        Image.fromarray(fl[nm]).save(out / "tex" / f"floor_{nm}.png", compress_level=3)
    meta.update(floor_strike=fl["strike"], floor_rough_mean=fl["rough_mean"], floor_vein_frac=fl["vein_frac"])
    rib = bake_ribs4(log)
    for nm in ("albedo", "normal", "orm", "emissive"):
        Image.fromarray(rib[nm]).save(out / "tex" / f"rib_{nm}.png")
    meta["rib_emissive_frac"] = rib["emissive_frac"]
    import detail4 as d4
    tiles = {}
    for name, fn, kw in (("rock08", d4.rock_tile, dict(size_m=0.8)), ("rock05", d4.rock_tile, dict(size_m=0.5)), ("floor", d4.floor_tile, dict(size_m=1.0))):
        t = fn(n=1024, **kw)
        Image.fromarray(t["normal"]).save(out / "tex" / f"detail_{name}_normal.png", compress_level=3)
        Image.fromarray(t["albedo"]).save(out / "tex" / f"detail_{name}_albedo.png", compress_level=3)
        tiles[name] = {k: v for k, v in t.items() if k not in ("normal", "albedo")}
    meta["tiles"] = tiles
    (out / "tex" / "bake.json").write_text(json.dumps(meta, indent=1, default=str))
    log(f"bake done ({time.time() - t0:.0f}s) {meta}")


# ---- glb ------------------------------------------------------------------------------------------------------------------------
def _resize(a, n):
    from PIL import Image
    if a.shape[0] == n:
        return a
    return np.asarray(Image.fromarray(a).resize((n, n), Image.LANCZOS))


def _srgb_mean_linear(a):
    x = a.astype(np.float64) / 255.0
    lin = np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4)
    return float(lin.mean())


def _cat(a, b):
    off = len(a["pos"])
    return {k: (np.concatenate([a[k], b[k]]) if k != "idx" else np.concatenate([a["idx"], b["idx"] + off])) for k in ("pos", "nrm", "uv", "tan", "col", "idx")}


def _sub(b, sel):
    ids = b["idx"][sel]
    used, inv = np.unique(ids.reshape(-1), return_inverse=True)
    return {k: (b[k][used] if k != "idx" else inv.reshape(-1, 3)) for k in ("pos", "nrm", "uv", "tan", "col", "idx")}


# rib emissive by depth: (z lo, z hi, factor relative to the variant's amount). Nothing for z < -2 (the screen third).
RIB_BANDS = [(-99.0, -2.0, 0.0), (-2.0, 1.0, 0.25), (1.0, 3.5, 0.6), (3.5, 99.0, 1.0)]


def make_glb4(path, name, geo, tex, tile="08", emissive=0.30, viewer=False, markup=True):
    from glb4_out import Glb4
    rock, floor, tube, blob = geo["rock"], geo["floor"], geo["tube"], geo["blob"]
    g = Glb4("worlds/grown-theater/grow4.py")
    big = not viewer
    rk, rf, rb, orm_r = (2048, 2048, 1024, 1024) if big else (1024, 1024, 512, 512)
    qa, qn = (90, 92) if big else (82, 90)
    TL = {"08": 0.8, "05": 0.5}[tile]
    t_ralb = g.texture(_resize(tex["rock_albedo"], rk), "jpg", qa)
    t_rorm = g.texture(_resize(tex["rock_orm"], orm_r), "jpg", 86)
    t_remi = g.texture(_resize(tex["rock_emissive"], rk), "png" if big else "jpg", 92 if big else 80)
    t_rdn = g.texture(tex[f"detail_rock{tile}_normal"], "jpg", qn if big else 80)
    t_falb = g.texture(_resize(tex["floor_albedo"], rf), "jpg", 92)
    t_form = g.texture(_resize(tex["floor_orm"], rf), "jpg", 92)
    t_fdn = g.texture(tex["detail_floor_normal"] if big else _resize(tex["detail_floor_normal"], 512), "jpg", qn if big else 82)
    t_balb = g.texture(_resize(tex["rib_albedo"], rb), "jpg", qa)
    t_bnrm = g.texture(_resize(tex["rib_normal"], rb), "jpg", qn)
    t_borm = g.texture(_resize(tex["rib_orm"], rb), "jpg", 86)
    t_bemi = g.texture(_resize(tex["rib_emissive"], rb), "png")
    mk = {}
    if markup:
        t_rda = g.texture(tex[f"detail_rock{tile}_albedo"], "jpg", 90) if big else None
        t_fda = g.texture(tex["detail_floor_albedo"], "jpg", 90) if big else None
        d_rock = {"uv": 1, "normal": "normalTexture"}
        d_floor = {"uv": 1, "normal": "normalTexture"}
        mk["Rock"] = {"detail": d_rock}
        mk["Floor"] = {"detail": d_floor, "clearcoat": 1.0, "clearcoat_roughness": 0.03}
        if big:
            d_rock["albedo"] = t_rda
            d_floor["albedo"] = t_fda
            mk["Rock"]["albedo_gain"] = round(1.0 / _srgb_mean_linear(tex[f"detail_rock{tile}_albedo"]), 3)
            mk["Floor"]["albedo_gain"] = round(1.0 / _srgb_mean_linear(tex["detail_floor_albedo"]), 3)
    g.markup = mk or None
    e = float(emissive)
    m_rock = g.material("Rock", base_tex=t_ralb, normal_tex=t_rdn, normal_texcoord=1, orm_tex=t_rorm, rough=1.0, emis_tex=t_remi, emis_factor=(e, e, e))
    m_floor = g.material("Floor", base_tex=t_falb, normal_tex=t_fdn, normal_texcoord=1, orm_tex=t_form, rough=1.0)
    m_ribs = []
    for i, (lo, hi, rel) in enumerate(RIB_BANDS):
        if rel == 0:
            m_ribs.append(g.material("Rib", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0))
        else:
            m_ribs.append(g.material(f"RibGlow{i}", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0, emis_tex=t_bemi, emis_factor=(e * rel,) * 3))
    # UV1: rock stored in metres of the job's tile; rescale to this variant's tile
    r = float(np.median((rock["pos"] * rock["tan"][:, :3]).sum(1)[np.abs(rock["uv1"][:, 0]) > 0.5] / rock["uv1"][np.abs(rock["uv1"][:, 0]) > 0.5, 0]))
    r = min((0.8, 1.0), key=lambda x: abs(x - r))
    rock_uv1 = rock["uv1"] * (r / TL)
    # floor: rotate the tile to the strike
    sx, sz = tex["floor_strike"]
    Tn = np.array([sx, 0, sz]); Bn = np.cross([0, 1, 0], Tn)
    fp = floor["pos"]
    floor_uv1 = np.stack([fp @ Tn, -(fp @ Bn)], 1) / 1.0
    floor_tan = np.tile([sx, 0.0, sz, 1.0], (len(fp), 1))
    tn = None if viewer else True
    nodes = [("Floor", g.mesh("Floor", floor["pos"], floor["nrm"], floor["idx"], m_floor, uv=floor["uv"], tan=floor_tan if tn else None, uv1=floor_uv1)),
             ("Rock", g.mesh("Rock", rock["pos"], rock["nrm"], rock["idx"], m_rock, uv=rock["uv"], tan=rock["tan"] if tn else None, uv1=rock_uv1))]
    rib_all = _cat(tube, blob)
    zc = rib_all["pos"][rib_all["idx"]][:, :, 2].mean(1)
    rib_tris = 0
    for i, (lo, hi, rel) in enumerate(RIB_BANDS):
        sel = (zc >= lo) & (zc < hi)
        if not sel.any():
            continue
        b = _sub(rib_all, sel)
        rib_tris += int(len(b["idx"]))
        nm = "Ribs" if rel == 0 else f"RibsGlow{i}"
        nodes.append((nm, g.mesh(nm, b["pos"], b["nrm"], b["idx"], m_ribs[i], uv=b["uv"], tan=b["tan"] if tn else None, col=b["col"] if tn else None)))
    g.build(nodes, screen_light=dict(energy=1.0, range=14.0), extras={"variant": name, "grown_theater_4": True, "detail_tile_m": TL, "emissive": e})
    g.env.update(ambient=[0.10, 0.10, 0.11], ambient_energy=1.0)
    size = g.write(path, f"grown-theater-4 {name}")
    return dict(path=str(path), bytes=size, texture_bytes=g.image_bytes, triangles=int(len(floor["idx"]) + len(rock["idx"]) + rib_tris), rock_tris=int(len(rock["idx"])),
                rib_tris=rib_tris, floor_tris=int(len(floor["idx"])), rock_vertices=int(len(rock["pos"])), detail_texels_per_m=1024.0 / TL, floor_detail_texels_per_m=1024.0 if big else 512.0,
                uv1_stored_tile=r)


VARIANTS4 = {"A": dict(tile="08", emissive=0.30, label="best guess"), "B": dict(tile="05", emissive=0.30, label="0.5 m detail tile (2048 texels/m)"),
             "C": dict(tile="08", emissive=0.90, label="emissive 0.9")}


def glb_stage(out):
    from PIL import Image
    z = np.load(out / "geo.npz")
    geo = {n: {k[len(n) + 1:]: z[k] for k in z.files if k.startswith(n + "_")} for n in ("rock", "floor", "tube", "blob")}
    L = lambda n: np.asarray(Image.open(out / "tex" / n))
    names = ["rock_albedo", "rock_orm", "rock_emissive", "floor_albedo", "floor_orm", "rib_albedo", "rib_normal", "rib_orm", "rib_emissive",
             "detail_rock08_normal", "detail_rock08_albedo", "detail_rock05_normal", "detail_rock05_albedo", "detail_floor_normal", "detail_floor_albedo"]
    tex = {n: L(n + ".png") for n in names}
    meta = json.loads((out / "tex" / "bake.json").read_text())
    tex["floor_strike"] = meta["floor_strike"]
    res = {}
    full, view = out / "glb4-full", out / "glb4"
    full.mkdir(exist_ok=True); view.mkdir(exist_ok=True)
    for nm, kw in VARIANTS4.items():
        kw = dict(kw); kw.pop("label")
        res[nm] = make_glb4(full / f"{nm}-theater4.glb", nm, geo, tex, viewer=False, **kw)
        res[nm + "-viewer"] = make_glb4(view / f"{nm}-theater4-viewer.glb", nm, geo, tex, viewer=True, **kw)
        log(nm, res[nm]["bytes"], res[nm + "-viewer"]["bytes"])
    (out / "glb4.json").write_text(json.dumps(res, indent=1))


def facets_of_glb(path):
    """Joint-plane facet report of the mesh named 'Rock' in an existing glb (iteration 3's A, for the 'before' number)."""
    import struct
    b = open(path, "rb").read()
    jl, _ = struct.unpack("<II", b[12:20])
    js = json.loads(b[20:20 + jl])
    bin0 = 20 + jl + 8
    buf = b[bin0:]
    mesh = next(m for m in js["meshes"] if m["name"] == "Rock")["primitives"][0]

    def acc(i):
        a = js["accessors"][i]
        bv = js["bufferViews"][a["bufferView"]]
        dt = {5126: np.float32, 5125: np.uint32, 5123: np.uint16}[a["componentType"]]
        nc = {"VEC3": 3, "SCALAR": 1}[a["type"]]
        return np.frombuffer(buf, dt, a["count"] * nc, bv["byteOffset"] + a.get("byteOffset", 0)).reshape(-1, nc)
    pos = acc(mesh["attributes"]["POSITION"]).astype(np.float64)
    idx = acc(mesh["indices"]).reshape(-1, 3).astype(np.int64)
    P = dict(grow2.BASE); P.update(grow2.VARIANTS[g3.VARIANT])
    C = dict(chm.CHAMBERS[P["chamber"]]); C["ramp_rise"] = 0.0
    ch = chm.Chamber(C)
    return shell4.facet_report(pos, idx, ch.N, FACET_DEG)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--stage", required=True, choices=["geometry", "bake", "glb", "all", "facets", "shelldbg"])
    ap.add_argument("--out", default="out4")
    ap.add_argument("--glb", default="")
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    if a.stage == "facets":
        r = facets_of_glb(a.glb)
        log(json.dumps(r, indent=1))
        (out / "facets-before.json").write_text(json.dumps(r, indent=1))
        return
    if a.stage == "shelldbg":
        P, C, ch0 = g3.build_chamber(log)
        ch, v, v2, F2, before, info = snapped_shell(C, list(ch0.chip_spec), log)
        np.savez(out / "snapped.npz", v=v2.astype(np.float32), F=F2.astype(np.int32), N=ch.N)
        log("saved", len(F2))
    if a.stage in ("geometry", "all"):
        geometry(out)
    if a.stage in ("bake", "all"):
        bake(out)
    if a.stage in ("glb", "all"):
        glb_stage(out)


if __name__ == "__main__":
    main()
