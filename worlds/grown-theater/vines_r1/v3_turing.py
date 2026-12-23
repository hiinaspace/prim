"""Variety 3: Gray-Scott reaction-diffusion grown over the rock surface (Turing coral / brain-lichen), as a relief overlay.

An overlay copy of a wall patch (offset 4 mm) gets its own UV atlas (xatlas); Gray-Scott (Pearson's parameters in the maze/coral regime,
Karl Sims' 9-point Laplacian, no-flux at chart borders) is run in that atlas from scattered seed spots and stopped while the fronts are
still travelling, so growing fronts, colonies and bare rock are all visible. The V field becomes an alpha-cut mask (cells stand off the rock),
a tangent-space normal map (relief), albedo and an emissive map (bright cell cores). Maps are 2048 px; the simulation runs at 1024 and is
upsampled with a cubic filter so contours stay smooth at 0.5 m."""
import numpy as np
from scipy import ndimage
from vinelib import norm
from common import smooth_noise, make_focus, pick_close

RGB = (0.75, 0.30, 0.95)


def gray_scott(mask, seeds_rc, steps, f=0.0545, k=0.062, Du=1.0, Dv=0.5, dt=1.0, rng=None):
    M = mask.astype(np.float32)
    U = np.ones(mask.shape, np.float32)
    V = np.zeros(mask.shape, np.float32)
    for r, c in seeds_rc:
        rr, cc = np.ogrid[:mask.shape[0], :mask.shape[1]]
        blob = (rr - r) ** 2 + (cc - c) ** 2 < 64
        U[blob] = 0.5; V[blob] = 0.25
    V += (rng.random(mask.shape).astype(np.float32) * 0.01)
    V *= M

    W = np.array([[.05, .2, .05], [.2, 0, .2], [.05, .2, .05]], np.float32)
    CM = ndimage.correlate(M, W, mode="constant")

    def lap(X):
        return (ndimage.correlate(X * M, W, mode="constant") - X * CM) * M
    for s in range(steps):
        uvv = U * V * V
        U += dt * (Du * lap(U) - uvv + f * (1 - U))
        V += dt * (Dv * lap(V) + uvv - (f + k) * V)
        U *= 1; V *= 1
        if s % 500 == 0:
            np.clip(U, 0, 1, out=U); np.clip(V, 0, 1, out=V)
    return U, V


def build(surf, seed=31, rock=None, sec=None, rd_res=1024, out_res=2048, steps=6500):
    import xatlas
    import rock_bake as rb
    rng = np.random.default_rng(seed)
    P, N, F = sec["pos"], sec["nrm"], sec["idx"]
    c = P[F].mean(1)
    fn = norm(np.cross(P[F][:, 1] - P[F][:, 0], P[F][:, 2] - P[F][:, 0]))
    # one connected-ish wall region: faces that look into the room, between 0.5 and 3.2 m, 2.4 m along the wall
    m = (c[:, 1] > 0.5) & (c[:, 1] < 3.3) & (c[:, 2] > -1.9) & (c[:, 2] < 0.7) & (c[:, 0] < -3.0)
    nvert = norm(N[F].sum(1))
    m &= nvert[:, 0] > 0.2
    f = F[m]
    used, inv = np.unique(f, return_inverse=True)
    pv = P[used] + N[used] * 0.004
    pn = N[used]
    pf = inv.reshape(-1, 3).astype(np.uint32)
    vmap, idx, uvs = xatlas.parametrize(pv.astype(np.float32), pf)
    pos = pv[vmap].astype(np.float32); nrm = pn[vmap].astype(np.float32); uv = uvs.astype(np.float32); idx = idx.astype(np.int32)
    tan = np.zeros((len(pos), 4), np.float32); tan[:, 0] = 1; tan[:, 3] = 1
    r_rd = rb.rasterize_uv_attributes(pos, nrm, tan, uv, idx, res=rd_res)
    mask = r_rd["mask"]
    print(f"  v3 patch: {len(idx)} tris, {len(pos)} verts, atlas coverage {mask.mean():.2f}")
    rr, cc = np.nonzero(mask)
    pick = rng.choice(len(rr), size=min(28, len(rr)), replace=False)
    U, V = gray_scott(mask, list(zip(rr[pick], cc[pick])), steps, rng=rng)
    V = rb.dilate_uv_image(V.astype(np.float32), mask, radius_px=8)
    # upsample (cubic), smooth a little so the contour is clean at 0.5 m
    Vh = ndimage.zoom(V, out_res / rd_res, order=3)
    Vh = ndimage.gaussian_filter(Vh, 0.8)
    r_hi = rb.rasterize_uv_attributes(pos, nrm, tan, uv, idx, res=out_res)
    mh = r_hi["mask"]
    v = np.clip((Vh - 0.10) / 0.22, 0, 1)
    h = ndimage.gaussian_filter(v, 1.2)
    gy, gx = np.gradient(h)
    s = 5.0
    n = np.stack([-gx * s, -gy * s, np.ones_like(h)], -1)
    n = n / np.linalg.norm(n, axis=-1, keepdims=True)
    normal = ((n * 0.5 + 0.5) * 255 + 0.5).astype(np.uint8)
    alpha = np.clip((v - 0.35) / 0.1, 0, 1)
    nz = smooth_noise(seed + 1, kmin=6, kmax=16)
    ptex = r_hi["pos"]
    tone = 0.5 + 0.5 * np.clip(nz(ptex.reshape(-1, 3)).reshape(h.shape) * 0.5 + 0.5, 0, 1)
    core = np.clip((v - 0.75) / 0.25, 0, 1)
    edge = 1 - core
    alb = np.stack([0.10 + 0.07 * edge, 0.085 + 0.05 * edge, 0.11 + 0.08 * edge], -1) * (0.7 + 0.5 * tone)[..., None]
    alb = np.clip(alb, 0, 1) ** (1 / 2.2)
    a8 = np.dstack([(alb * 255 + 0.5).astype(np.uint8), (alpha * 255 + 0.5).astype(np.uint8)])
    em = (np.clip(core * (0.55 + 0.45 * tone), 0, 1))[..., None] * np.array(RGB)[None, None]
    em8 = (np.clip(em, 0, 1) ** (1 / 2.2) * 255 + 0.5).astype(np.uint8)
    # emitters: bright cell cores, thinned to ~3 cm
    ys, xs = np.nonzero((core > 0.5) & mh)
    sel = rng.permutation(len(ys))
    P_e = ptex[ys[sel], xs[sel]]; N_e = r_hi["nrm"][ys[sel], xs[sel]]
    keep = []
    from scipy.spatial import cKDTree
    thin = cKDTree(P_e)
    taken = np.zeros(len(P_e), bool)
    for i in range(len(P_e)):
        if taken[i]:
            continue
        keep.append(i)
        for j in thin.query_ball_point(P_e[i], 0.03):
            taken[j] = True
    P_e, N_e = P_e[keep], N_e[keep]
    P_e = P_e + N_e * 0.004
    E_e = np.tile(np.array(RGB) * 0.9, (len(P_e), 1))
    focus = make_focus(P_e, N_e)
    pc = pick_close(surf, P_e, rng)
    if pc is not None:
        p, cam, _pn = pc
        focus["close"] = {"pos": cam.tolist(), "look": p.tolist(), "fov": 70}
        focus["mid"] = {"pos": (p + norm(cam - p) * 1.6).tolist(), "look": p.tolist(), "fov": 70}
    from vinelib import palette
    pal = palette([(0, (0.1, 0.1, 0.1)), (1, (0.1, 0.1, 0.1))], [(0, (0, 0, 0)), (1, (0, 0, 0))])
    part = dict(name="Vines_turing", pos=pos, nrm=nrm, uv=uv, idx=idx, pal=pal, emis_factor=(1.4, 1.4, 1.4), rough=0.5, alpha=0.5, double=False,
                extra={"albedo": a8, "emis": em8, "normal": normal}, normal_scale=1.0)
    stats = dict(patch_tris=len(idx), tris=len(idx), atlas_cov=float(mask.mean()), v_cover=float((alpha[mh] > 0.5).mean()), emitters=len(P_e),
                 rd_steps=steps, tex="3 x %d^2 RGBA/RGB png" % out_res)
    return dict(part=part, emit=(P_e, N_e, E_e), focus=focus, stats=stats)
