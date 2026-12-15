"""Grown theater iteration 4: crisp joint-plane rock shell.

Iteration 3 meshed the chamber field with marching cubes at 6 cm and decimated it, so every crease between two joint planes was a 6 cm chamfer
strip and the decimator turned those into grid-aligned stair-steps. Here the same field is meshed at a finer pitch and every vertex that
sits on (or within about a voxel of) a known joint plane or a crease/corner between two or three of them is moved exactly onto that plane,
line or point. The joint planes are known exactly: the cells of `chamber.Chamber` are axis-aligned boxes in joint coordinates t = N p, and
the cavity surface lies on t_k = bound -/+ 0.03 m (the field inflates removed cells by 3 cm). After snapping, coplanar triangles are exactly
coplanar, so the decimator can merge them at zero error (lossless pass), and what is left of the triangle budget goes to the curved parts
(chip dishes, the amplitude transition, the plain base walls).
"""
import numpy as np

INFLATE = 0.03  # chamber.field: best - 0.03


def face_normals(v, F):
    t = v[F]
    n = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
    a = np.linalg.norm(n, axis=1)
    return n / np.maximum(a, 1e-30)[:, None], 0.5 * a


def vertex_normals(v, F):
    t = v[F]
    n = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])  # area-weighted
    vn = np.zeros_like(v)
    for c in range(3):
        np.add.at(vn, F[:, c], n)
    return vn / np.maximum(np.linalg.norm(vn, axis=1), 1e-30)[:, None]


def snap_to_planes(v, F, ch, h, log=print, tol_k=1.3, move_k=1.7):
    """Move vertices onto the joint planes they belong to. Returns (new v, info dict)."""
    N = ch.N
    n = len(v)
    vn = vertex_normals(v, F)
    t = v @ N.T
    a = ch.amp_mask(v[:, 0], v[:, 1], v[:, 2])
    elig = a > 0.97
    for c, rad in getattr(ch, "chip_spec", []):
        elig &= np.linalg.norm(v - c, axis=1) > rad + 0.5 * tol_k * h
    tol = tol_k * h
    pv = np.zeros((n, 3))
    d = np.full((n, 3), np.inf)
    for k in range(3):
        for s in (+1, -1):  # s=+1: cavity on the +t side, plane at b - off, outward (into the cavity) normal +N_k
            cand = ch.bounds[k] - s * INFLATE
            cand = np.sort(cand)
            i = np.clip(np.searchsorted(cand, t[:, k]), 1, len(cand) - 1)
            c0, c1 = cand[i - 1], cand[i]
            pick = np.where(np.abs(c1 - t[:, k]) < np.abs(c0 - t[:, k]), c1, c0)
            dd = np.abs(pick - t[:, k])
            agree = (vn @ N[k]) * s > 0.25
            better = (dd < d[:, k]) & agree
            d[:, k] = np.where(better, dd, d[:, k])
            pv[:, k] = np.where(better, pick, pv[:, k])
    near = (d < tol) & elig[:, None]
    # solve per vertex: move to the intersection of the near planes (1, 2 or 3 of them) by minimal displacement
    nv = v.copy()
    cnt = near.sum(1)
    info = {"vertices": int(n), "eligible": int(elig.sum()), "snapped1": 0, "snapped2": 0, "snapped3": 0, "rejected": 0}
    res = pv - t  # residual along each normal
    for subset in ((0,), (1,), (2,), (0, 1), (0, 2), (1, 2), (0, 1, 2)):
        sel = np.zeros(n, bool)
        m = np.zeros(3, bool)
        m[list(subset)] = True
        sel = (near == m[None, :]).all(1)
        if not sel.any():
            continue
        A = N[list(subset)]  # (m,3)
        G = A @ A.T
        if len(subset) > 1 and np.linalg.det(G) < (0.05 if len(subset) == 2 else 0.02):
            info["rejected"] += int(sel.sum())
            continue
        lam = np.linalg.solve(G, res[sel][:, list(subset)].T).T  # (cnt, m)
        dv = lam @ A
        ok = np.linalg.norm(dv, axis=1) < move_k * h
        idx = np.where(sel)[0][ok]
        nv[idx] = v[idx] + dv[ok]
        info[f"snapped{len(subset)}"] += int(ok.sum())
        info["rejected"] += int((~ok).sum())
    return nv, info


def weld(v, F, dec=6):
    """Merge coincident vertices and drop degenerate or duplicate triangles."""
    key = np.round(v * 10 ** dec).astype(np.int64)
    _, first, inv = np.unique(key, axis=0, return_index=True, return_inverse=True)
    inv = inv.reshape(-1)
    v2 = v[first]
    F2 = inv[F]
    ok = (F2[:, 0] != F2[:, 1]) & (F2[:, 1] != F2[:, 2]) & (F2[:, 0] != F2[:, 2])
    F2 = F2[ok]
    s = np.sort(F2, axis=1)
    _, ui = np.unique(s, axis=0, return_index=True)
    F2 = F2[np.sort(ui)]
    _, a = face_normals(v2, F2)
    F2 = F2[a > 1e-9]
    used, inv2 = np.unique(F2.reshape(-1), return_inverse=True)
    return v2[used], inv2.reshape(-1, 3)


def simplify(v, F, target, log=print):
    """Quadric edge collapse in passes of at most 90 % each (one call of the library stalls near 10 % of the input): coplanar regions collapse
    first at zero error, so the budget ends up in the curved parts."""
    import fast_simplification as fs
    v1, F1 = v.astype(np.float32), F.astype(np.uint32)
    for i in range(10):
        n = len(F1)
        if n <= target:
            break
        v1, F1 = fs.simplify(v1, F1, target_reduction=min(0.9, 1.0 - target / n), agg=7)
        v1, F1 = v1.astype(np.float32), F1.astype(np.uint32)
        log(f"  QEM pass {i}: {n} -> {len(F1)} triangles")
    return v1.astype(np.float64), F1.astype(np.int64)


def facet_report(v, F, N, deg=3.0):
    """Triangles whose normal is within `deg` of +-N_k for some joint set k (a 'joint-plane facet') versus other; by count and area."""
    n, a = face_normals(v, F)
    c = np.abs(n @ N.T)  # (T,3)
    best = c.max(1)
    k = c.argmax(1)
    joint = best > np.cos(np.radians(deg))
    up = (np.abs(n[:, 1]) > np.cos(np.radians(deg)))
    return dict(tris=int(len(F)), joint_tris=int(joint.sum()), joint_tri_frac=float(joint.mean()),
                area_m2=float(a.sum()), joint_area_frac=float(a[joint].sum() / a.sum()),
                per_set_tris=[int((joint & (k == i)).sum()) for i in range(3)],
                other_tris=int((~joint).sum()), other_area_frac=float(a[~joint].sum() / a.sum()),
                horizontal_tris=int((up & ~joint).sum()))


def snap_safe(v, F, ch, h, log=print, rounds=3):
    """snap_to_planes, then put back any vertex of a triangle the snap turned inside out (up to `rounds` times), weld, and drop what is left degenerate."""
    n0, _ = face_normals(v, F)
    v2, info = snap_to_planes(v, F, ch, h, log)
    fl = np.abs(v2[:, 1]) < 0.004
    v2[fl, 1] = 0.0
    for r in range(rounds):
        n1, _ = face_normals(v2, F)
        bad = (n0 * n1).sum(1) < 0.0
        log(f"  snap round {r}: {int(bad.sum())} flipped triangles")
        if not bad.any():
            break
        vb = np.unique(F[bad].reshape(-1))
        v2[vb] = v[vb]
    info["flipped_after"] = int(bad.sum())
    v3, F3 = weld(v2, F)
    return v3, F3, info
