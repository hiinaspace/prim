"""Variety 3b: reaction-diffusion lichen ground cover that follows the rock faces (pass 2 of v3).

An overlay copy (offset 3 mm) of the rock faces the seat sees gets its own xatlas atlas. Gray-Scott runs in that atlas with no-flux at the chart
borders, so a colony stops where the face ends (an edge or a crevice). Seeds sit on the faces themselves (a random 55% of the charts, one to
three seeds each); the reaction rate and the (f, k) regime (spots to coral) vary with a 3D noise sampled at the texel's world position, so growth
fronts are ragged and colonies change texture across the wall. The V field becomes a tangent-space normal map with crust detail (relief, no flat
decal), a pale grey-green albedo darkened at the rims, and an alpha cut. Glow is a thin growing edge plus sparse cells in a muted teal, about
a fifth of the pass-1 brightness. Triangles of the overlay that carry no lichen are dropped."""
import numpy as np
from scipy import ndimage
from scipy.spatial import cKDTree
from vinelib import norm, palette
from common import smooth_noise, SEAT

RGB = (0.20, 0.85, 0.65)


def gray_scott(mask, seeds_rc, steps, F, K, R, Du=1.0, Dv=0.5, dt=1.0, rng=None):
    M = mask.astype(np.float32)
    U = np.ones(mask.shape, np.float32)
    V = np.zeros(mask.shape, np.float32)
    rr, cc = np.ogrid[:mask.shape[0], :mask.shape[1]]
    for r, c in seeds_rc:
        blob = (rr - r) ** 2 + (cc - c) ** 2 < 49
        U[blob] = 0.5; V[blob] = 0.25
    V += rng.random(mask.shape).astype(np.float32) * 0.005
    V *= M
    W = np.array([[.05, .2, .05], [.2, 0, .2], [.05, .2, .05]], np.float32)
    CM = ndimage.correlate(M, W, mode="constant")

    def lap(X):
        return (ndimage.correlate(X * M, W, mode="constant") - X * CM) * M
    for s in range(steps):
        uvv = R * U * V * V
        U += dt * (Du * lap(U) - uvv + F * (1 - U))
        V += dt * (Dv * lap(V) + uvv - (F + K) * V)
        if s % 500 == 0:
            np.clip(U, 0, 1, out=U); np.clip(V, 0, 1, out=V)
    return U, V


def build(surf, seed=33, rock=None, sec=None, region=None, rd_res=1024, out_res=2048, steps=8000, lite=False):
    import xatlas
    import rock_bake as rb
    rng = np.random.default_rng(seed)
    P, N, F = sec["pos"], sec["nrm"], sec["idx"]
    c = P[F].mean(1)
    vn = norm(N[F].sum(1))
    d, j = surf.tree.query(c)
    m = (d < 0.05) & (np.sum(vn * norm(SEAT - c), 1) > 0.05)
    if region is not None:
        m &= region[j]
    f = F[m]
    used, inv = np.unique(f, return_inverse=True)
    pv = P[used] + N[used] * 0.003
    pn = N[used]
    pf = inv.reshape(-1, 3).astype(np.uint32)
    vmap, idx, uvs = xatlas.parametrize(pv.astype(np.float32), pf)
    pos = pv[vmap].astype(np.float32); nrm = pn[vmap].astype(np.float32); uv = uvs.astype(np.float32); idx = idx.astype(np.int32)
    tan = np.zeros((len(pos), 4), np.float32); tan[:, 0] = 1; tan[:, 3] = 1
    r_rd = rb.rasterize_uv_attributes(pos, nrm, tan, uv, idx, res=rd_res)
    mask = r_rd["mask"]
    print(f"  v3b overlay: {len(idx)} tris, atlas coverage {mask.mean():.2f}")
    # noise at texel world positions: growth speed (ragged fronts) and the spots<->coral regime
    n_speed = smooth_noise(seed + 5, kmin=8, kmax=26)
    n_regime = smooth_noise(seed + 6, kmin=3, kmax=9)
    pm = r_rd["pos"].reshape(-1, 3)
    sp = n_speed(pm).reshape(mask.shape)
    Rf = np.clip(0.85 + 0.5 * sp, 0.30, 1.0).astype(np.float32)
    rg = np.clip(0.5 + 0.6 * n_regime(pm).reshape(mask.shape), 0, 1).astype(np.float32)
    Ff = (0.0545 + (0.0585 - 0.0545) * rg).astype(np.float32)
    Kf = (0.0620 + (0.0615 - 0.0620) * rg).astype(np.float32)
    # seeds on charts (connected components of the eroded mask)
    lab, nl = ndimage.label(ndimage.binary_erosion(mask, iterations=2))
    seeds = []
    objs = ndimage.find_objects(lab)
    for li in range(1, nl + 1):
        if rng.random() > 0.85:
            continue
        ys, xs = np.nonzero(lab[objs[li - 1]] == li)
        if len(ys) < 60:
            continue
        for _ in range(1 + int(rng.random() < 0.7) + int(rng.random() < 0.4) + int(rng.random() < 0.2)):
            k = rng.integers(len(ys))
            seeds.append((ys[k] + objs[li - 1][0].start, xs[k] + objs[li - 1][1].start))
    print(f"  charts {nl}, seeds {len(seeds)}")
    U, V = gray_scott(mask, seeds, steps, Ff, Kf, Rf, rng=rng)
    V = rb.dilate_uv_image(V.astype(np.float32), mask, radius_px=8)
    Vh = ndimage.gaussian_filter(ndimage.zoom(V, out_res / rd_res, order=3), 0.7)
    r_hi = rb.rasterize_uv_attributes(pos, nrm, tan, uv, idx, res=out_res)
    mh = r_hi["mask"]
    ptex = r_hi["pos"]
    Vm = ndimage.gaussian_filter(ndimage.maximum_filter(Vh, size=11), 2.0)   # thicken the worms into ragged colonies with holes
    v = np.clip((Vm - 0.09) / 0.16, 0, 1)
    # crust detail: fine granular height on top of the field
    g1 = ndimage.gaussian_filter(rng.normal(size=v.shape).astype(np.float32), 1.1)
    g1 /= max(g1.std(), 1e-6)
    cellv = np.clip(ndimage.gaussian_filter(Vh, 0.8) / 0.30, 0, 1)   # the reaction-diffusion cells themselves stand proud inside the colony
    h = ndimage.gaussian_filter(0.45 * v + 0.75 * cellv * v, 0.9) * (1.0 + 0.10 * g1) + 0.05 * g1 * v
    gy, gx = np.gradient(h)
    s = 6.0
    nn_ = np.stack([-gx * s, -gy * s, np.ones_like(h)], -1)
    nn_ = nn_ / np.linalg.norm(nn_, axis=-1, keepdims=True)
    normal = ((nn_ * 0.5 + 0.5) * 255 + 0.5).astype(np.uint8)
    alpha = np.clip((v - 0.32) / 0.12, 0, 1)
    nz = smooth_noise(seed + 1, kmin=5, kmax=14)
    tone = np.clip(nz(ptex.reshape(-1, 3)).reshape(h.shape) * 0.5 + 0.5, 0, 1)
    rim = 0.5 * (1 - np.clip((v - 0.35) / 0.55, 0, 1))                    # darker toward the cell edge
    pale = np.stack([0.62 - 0.10 * tone, 0.68 - 0.06 * tone, 0.58 + 0.02 * tone], -1)  # grey-green mineral (sRGB-ish)
    alb = pale * (0.55 + 0.45 * (1 - rim * 0.8))[..., None] * (0.97 + 0.04 * g1[..., None]) * (0.70 + 0.30 * cellv)[..., None]
    alb = np.clip(alb, 0, 1) ** 2.2
    alb = np.clip(alb, 0, 1) ** (1 / 2.2)
    a8 = np.dstack([(alb * 255 + 0.5).astype(np.uint8), (alpha * 255 + 0.5).astype(np.uint8)])
    # glow: thin growing edge (outer rim of the front), only on some stretches, plus sparse cells; about a fifth of the old brightness
    edge = np.exp(-((Vh - 0.13) / 0.035) ** 2)
    edge_gate = np.clip(smooth_noise(seed + 2, kmin=10, kmax=30)(ptex.reshape(-1, 3)).reshape(h.shape) * 0.8 + 0.3, 0, 1)
    cells = ((rng.random(v.shape) < 0.0012) & (v > 0.7)).astype(np.float32)
    cells = ndimage.gaussian_filter(cells, 1.6) * 14.0
    em = np.clip(0.20 * edge * edge_gate + 0.20 * np.clip(cells, 0, 1), 0, 0.22)[..., None] * np.array(RGB)[None, None]
    em8 = (np.clip(em, 0, 1) ** (1 / 2.2) * 255 + 0.5).astype(np.uint8)
    glow = (0.20 * edge * edge_gate + 0.20 * np.clip(cells, 0, 1))
    ys, xs = np.nonzero((glow > 0.05) & mh)
    sel = rng.permutation(len(ys))
    P_e = ptex[ys[sel], xs[sel]]; N_e = r_hi["nrm"][ys[sel], xs[sel]]
    keep = []
    if len(P_e):
        thin = cKDTree(P_e); taken = np.zeros(len(P_e), bool)
        for i in range(len(P_e)):
            if taken[i]:
                continue
            keep.append(i)
            for jj in thin.query_ball_point(P_e[i], 0.05):
                taken[jj] = True
    P_e, N_e = P_e[keep], N_e[keep]
    P_e = P_e + N_e * 0.004
    E_e = np.tile(np.array(RGB) * 0.5, (len(P_e), 1))
    # drop overlay triangles that carry no lichen (sample V at corners, edge midpoints and the centroid)
    uvp = uv[idx] * rd_res                                  # (T,3,2) in texels (x=u, y=v)
    smp = np.concatenate([uvp, (uvp[:, [0, 1, 2]] + uvp[:, [1, 2, 0]]) / 2, uvp.mean(1, keepdims=True)], 1)
    xi = np.clip(smp[..., 0].astype(int), 0, rd_res - 1); yi = np.clip(smp[..., 1].astype(int), 0, rd_res - 1)
    vmax = ndimage.maximum_filter(V, size=31)[yi, xi].max(1)
    keep_t = vmax > 0.10
    # drop stranded fragments: connected pieces (sharing original vertices) of fewer than 8 triangles
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components
    orig = vmap[idx[keep_t]]                       # original vertex ids per kept triangle corner
    tid = np.repeat(np.arange(len(orig)), 3); vid = orig.reshape(-1)
    uq, vi = np.unique(vid, return_inverse=True)
    A = coo_matrix((np.ones(len(vi)), (tid, vi)), shape=(len(orig), len(uq))).tocsr()
    ncomp, lab_t = connected_components((A @ A.T) > 0, directed=False)
    sizes = np.bincount(lab_t)
    ok_t = sizes[lab_t] >= 8
    kt = np.nonzero(keep_t)[0][ok_t]
    keep_t = np.zeros(len(idx), bool); keep_t[kt] = True
    idx2 = idx[keep_t]
    used2, inv2 = np.unique(idx2, return_inverse=True)
    pos, nrm, uv = pos[used2], nrm[used2], uv[used2]
    idx2 = inv2.reshape(-1, 3).astype(np.int32)
    # lichen sample points (for placing fronds out of it) from texels with cover
    ys, xs = np.nonzero((alpha > 0.6) & mh)
    sel = rng.permutation(len(ys))[:4000]
    lich_pts = ptex[ys[sel], xs[sel]]
    cen = None
    if len(lich_pts) > 50:   # dense spots (most lichen within 25 cm) for the 0.5 m view
        tl = cKDTree(lich_pts)
        cnt = np.array([len(x) for x in tl.query_ball_point(lich_pts, 0.25)])
        cen = lich_pts[np.argsort(-cnt)[:40]]
    pal = palette([(0, (0.1, 0.1, 0.1)), (1, (0.1, 0.1, 0.1))], [(0, (0, 0, 0)), (1, (0, 0, 0))])
    part = dict(name="Vines_lichen", pos=pos, nrm=nrm, uv=uv, idx=idx2, pal=pal, emis_factor=(1.0, 1.0, 1.0), rough=0.9, alpha=0.5, double=False,
                extra={"albedo": a8, "emis": em8, "normal": normal}, normal_scale=1.0)
    stats = dict(overlay_tris_before=int(len(idx)), tris=int(len(idx2)), atlas_cov=float(mask.mean()), v_cover=float((alpha[mh] > 0.5).mean()),
                 seeds=len(seeds), emitters=len(P_e), rd_steps=steps, tex="3 x %d^2 RGBA/RGB png" % out_res)
    return dict(part=part, emit=(P_e, N_e, E_e), pts=lich_pts if len(lich_pts) else pos, centres=cen, stats=stats, lichen_pts=lich_pts)
