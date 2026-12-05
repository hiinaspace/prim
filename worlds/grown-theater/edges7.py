"""Grown theater iteration 7: edge measurement and a tiny numpy shaded preview (used before and after, thresholds fixed once).

crease_runs(): a "crease run" is a chain of mesh edges with a dihedral angle over DIH_DEG between the two faces AND a hard normal split
(the stored corner normals of the two faces differ by more than SPLIT_DEG at either end of the edge), continued through a vertex only
while the next edge turns by less than TURN_DEG. Run length is the summed edge length. `need_split=False` drops the normal-split condition
(pure geometry: "where would a razor edge be if the shading were hard").
"""
import numpy as np

DIH_DEG, SPLIT_DEG, TURN_DEG = 30.0, 12.0, 30.0
BINS = [0.0, 0.25, 0.5, 1.0, 2.0, 4.0, 1e9]


def _angle(a, b):
    return np.degrees(np.arccos(np.clip((a * b).sum(1), -1, 1)))


def crease_runs(pos, nrm, idx, dih=DIH_DEG, split=SPLIT_DEG, turn=TURN_DEG, need_split=True):
    pos = np.asarray(pos, np.float64); nrm = np.asarray(nrm, np.float64); idx = np.asarray(idx, np.int64)
    key = np.round(pos * 1e4).astype(np.int64)
    _, wid = np.unique(key, axis=0, return_inverse=True)
    wid = wid.reshape(-1)
    V = int(wid.max()) + 1
    P = np.zeros((V, 3)); P[wid] = pos
    tri = wid[idx]
    t = pos[idx]
    fn = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
    fn /= np.maximum(np.linalg.norm(fn, axis=1), 1e-30)[:, None]
    ea, eb = tri.reshape(-1), tri[:, [1, 2, 0]].reshape(-1)
    fid = np.repeat(np.arange(len(tri)), 3)
    na = nrm[idx].reshape(-1, 3)
    nb = nrm[idx[:, [1, 2, 0]]].reshape(-1, 3)
    swap = ea > eb
    lo, hi = np.minimum(ea, eb), np.maximum(ea, eb)
    nlo = np.where(swap[:, None], nb, na); nhi = np.where(swap[:, None], na, nb)
    k = lo * V + hi
    order = np.argsort(k, kind="stable")
    ks = k[order]
    starts = np.flatnonzero(np.concatenate([[True], ks[1:] != ks[:-1]]))
    counts = np.diff(np.append(starts, len(ks)))
    two = starts[counts == 2]
    i, j = order[two], order[two + 1]
    dihd = _angle(fn[fid[i]], fn[fid[j]])
    spl = np.maximum(_angle(nlo[i], nlo[j]), _angle(nhi[i], nhi[j]))
    sel = dihd > dih
    if need_split:
        sel &= spl > split
    a, b = lo[i][sel], hi[i][sel]
    L = np.linalg.norm(P[a] - P[b], axis=1)
    n_e = len(a)
    if n_e == 0:
        return dict(runs=np.zeros(0), edges=0, longest=0.0, total=0.0, over1=0.0, hist={}, dihedral_edges=int(len(i)))
    # chain through vertices
    inc = {}
    for e in range(n_e):
        inc.setdefault(int(a[e]), []).append(e)
        inc.setdefault(int(b[e]), []).append(e)
    par = np.arange(n_e)

    def find(x):
        while par[x] != x:
            par[x] = par[par[x]]; x = par[x]
        return x
    cth = np.cos(np.radians(180.0 - turn))
    for v, es in inc.items():
        if len(es) < 2:
            continue
        dirs = []
        for e in es:
            o = int(b[e]) if int(a[e]) == v else int(a[e])
            d = P[o] - P[v]; d /= max(np.linalg.norm(d), 1e-12)
            dirs.append(d)
        dirs = np.array(dirs)
        C = dirs @ dirs.T
        used = set()
        pairs = sorted(((C[p, q], p, q) for p in range(len(es)) for q in range(p + 1, len(es))))
        for c, p, q in pairs:
            if c > cth:
                break
            if p in used or q in used:
                continue
            used.add(p); used.add(q)
            ra, rb = find(es[p]), find(es[q])
            if ra != rb:
                par[ra] = rb
    roots = np.array([find(e) for e in range(n_e)])
    runs_all = np.bincount(roots, weights=L, minlength=n_e)
    mid = 0.5 * (P[a] + P[b])
    cen = np.stack([np.bincount(roots, weights=L * mid[:, c], minlength=n_e) for c in range(3)], 1) / np.maximum(runs_all, 1e-9)[:, None]
    top_i = np.argsort(-runs_all)[:6]
    top = [dict(length=round(float(runs_all[i]), 2), centre=[round(float(x), 2) for x in cen[i]]) for i in top_i if runs_all[i] > 0]
    runs = runs_all[runs_all > 0]
    hist = {}
    for lo_, hi_ in zip(BINS[:-1], BINS[1:]):
        m = (runs >= lo_) & (runs < hi_)
        hist[f"{lo_:g}-{hi_:g}" if hi_ < 1e8 else f">={lo_:g}"] = dict(n=int(m.sum()), length_m=round(float(runs[m].sum()), 2))
    return dict(runs=runs, edges=int(n_e), longest=float(runs.max()), total=float(runs.sum()), over1=float(runs[runs > 1.0].sum()),
                n_over1=int((runs > 1.0).sum()), hist=hist, top=top, dihedral_edges=int(len(i)))


def report(pos, nrm, idx):
    out = {}
    for name, ns in (("hard_split", True), ("geometry_only", False)):
        r = crease_runs(pos, nrm, idx, need_split=ns)
        out[name] = {k: v for k, v in r.items() if k != "runs"}
        out[name]["longest"] = round(out[name]["longest"], 2); out[name]["total"] = round(out[name]["total"], 1); out[name]["over1"] = round(out[name]["over1"], 2)
    return out


# ---- tiny shaded preview -----------------------------------------------------------------------------------------------------------------
def render(pos, nrm, idx, eye, target, size=(640, 480), fov=62.0, light_off=(0.4, 0.6, 0.0), up=(0, 1, 0), albedo=0.62, ortho=None):
    """Z-buffer rasteriser, Lambert with one headlamp (offset from the eye) plus a weak sky term, per-vertex normals interpolated."""
    W, H = size
    eye = np.asarray(eye, float); target = np.asarray(target, float)
    f = target - eye; f /= np.linalg.norm(f)
    r = np.cross(f, up); r /= np.linalg.norm(r)
    u = np.cross(r, f)
    lamp = eye + np.asarray(light_off)
    pc = np.stack([(pos - eye) @ r, (pos - eye) @ u, (pos - eye) @ f], 1)
    tf = np.tan(np.radians(fov) / 2)
    z = np.maximum(pc[:, 2], 1e-3)
    sx = pc[:, 0] / z / tf * 0.5 * H + 0.5 * W
    sy = (-pc[:, 1] / z / tf * 0.5 * H + 0.5 * H)
    img = np.zeros((H, W)); zb = np.full((H, W), 1e9)
    tr = idx
    ok = (pc[tr, 2] > 0.05).all(1)
    for t in np.nonzero(ok)[0]:
        a, b, c = tr[t]
        x0, x1 = int(max(min(sx[a], sx[b], sx[c]), 0)), int(min(max(sx[a], sx[b], sx[c]) + 1, W))
        y0, y1 = int(max(min(sy[a], sy[b], sy[c]), 0)), int(min(max(sy[a], sy[b], sy[c]) + 1, H))
        if x1 <= x0 or y1 <= y0:
            continue
        den = (sy[b] - sy[c]) * (sx[a] - sx[c]) + (sx[c] - sx[b]) * (sy[a] - sy[c])
        if abs(den) < 1e-9:
            continue
        X, Y = np.meshgrid(np.arange(x0, x1) + 0.5, np.arange(y0, y1) + 0.5)
        w0 = ((sy[b] - sy[c]) * (X - sx[c]) + (sx[c] - sx[b]) * (Y - sy[c])) / den
        w1 = ((sy[c] - sy[a]) * (X - sx[c]) + (sx[a] - sx[c]) * (Y - sy[c])) / den
        w2 = 1 - w0 - w1
        m = (w0 >= 0) & (w1 >= 0) & (w2 >= 0)
        if not m.any():
            continue
        zz = w0 * pc[a, 2] + w1 * pc[b, 2] + w2 * pc[c, 2]
        n = w0[..., None] * nrm[a] + w1[..., None] * nrm[b] + w2[..., None] * nrm[c]
        n /= np.maximum(np.linalg.norm(n, axis=2), 1e-9)[..., None]
        p = w0[..., None] * pos[a] + w1[..., None] * pos[b] + w2[..., None] * pos[c]
        ld = lamp - p; dist = np.linalg.norm(ld, axis=2)[..., None]; ld = ld / np.maximum(dist, 1e-6)
        sh = np.clip((n * ld).sum(2), 0, 1) / (1 + 0.5 * dist[..., 0] ** 2) * 1.4 + 0.10 * (0.5 + 0.5 * n[..., 1])
        sub_z = zb[y0:y1, x0:x1]
        upd = m & (zz < sub_z)
        sub_z[upd] = zz[upd]
        img[y0:y1, x0:x1][upd] = sh[upd]
    return (np.clip(img * albedo * 1.6, 0, 1) ** (1 / 2.2) * 255).astype(np.uint8)
