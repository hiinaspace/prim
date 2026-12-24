"""c4 load-path ribs: a structural solver, not a stylist, places the ribs. The ceiling slabs hang as point loads, the floor line at the walls is the
support, material may only grow in a shell close to the rock (never near the screen or over the seats), and topology optimisation (SIMP)
keeps the little of it that carries weight. Vertex colour = main stress direction (rgb) and how hard the bone works there (a)."""
import os

import numpy as np
from scipy import ndimage
from scipy.spatial import cKDTree
from common import surface, smoothstep

H = 0.105
VOL, ITERS = 0.045, 50


def ke_h8(nu=0.3):
    g = 1 / np.sqrt(3)
    D = np.zeros((6, 6)); D[:3, :3] = nu; D[range(3), range(3)] = 1 - nu; D[range(3, 6), range(3, 6)] = (1 - 2 * nu) / 2
    D /= (1 + nu) * (1 - 2 * nu)
    c = np.array([[-1, -1, -1], [1, -1, -1], [1, 1, -1], [-1, 1, -1], [-1, -1, 1], [1, -1, 1], [1, 1, 1], [-1, 1, 1]], float)
    K = np.zeros((24, 24))
    def B(x):
        dn = 0.125 * np.stack([c[:, 0] * (1 + c[:, 1] * x[1]) * (1 + c[:, 2] * x[2]), c[:, 1] * (1 + c[:, 0] * x[0]) * (1 + c[:, 2] * x[2]), c[:, 2] * (1 + c[:, 0] * x[0]) * (1 + c[:, 1] * x[1])]) * 2
        b = np.zeros((6, 24))
        for i in range(8):
            a, e, f = dn[:, i]
            b[:, 3 * i:3 * i + 3] = [[a, 0, 0], [0, e, 0], [0, 0, f], [e, a, 0], [0, f, e], [f, 0, a]]
        return b
    for x in np.array(np.meshgrid([-g, g], [-g, g], [-g, g])).reshape(3, -1).T:
        b = B(x); K += b.T @ D @ b / 8
    return K, D @ B((0, 0, 0)), c


def build(g, args):
    s = surface(g, 2048, args.cache)
    sel = np.random.default_rng(1).permutation(len(s["P"]))[:400000]
    P, N = s["P"][sel], s["N"][sel]
    tree = cKDTree(P)
    if os.environ.get("C4_SOLUTION"):      # re-mesh a saved solve
        q = np.load(os.environ["C4_SOLUTION"])
        return finish(g, args, *[q[k] for k in ("el", "rho", "lo", "n", "dirv", "work")], tree, N, P)
    lo, hi = P.min(0) - 0.1, P.max(0) + 0.1
    lo[1] = 0.0
    n = np.ceil((hi - lo) / H).astype(int)
    G = np.stack(np.meshgrid(*[lo[k] + (np.arange(n[k]) + 0.5) * H for k in range(3)], indexing="ij"), -1).reshape(-1, 3)
    d, i = tree.query(G, workers=-1)
    side = np.sum((G - P[i]) * N[i], 1)
    x, y, z = G.T
    depth = 0.34 + 0.26 * smoothstep(2.4, 3.6, y)
    act = (side > -0.16) & (d < depth)
    act &= ~((z < -4.3) & (np.abs(x) < 3.3) & (y < 4.2))
    act &= ~((d > 0.30) & (y < 2.1))
    act = act.reshape(n)
    lab, k = ndimage.label(act); act = lab == (np.argmax(np.bincount(lab.ravel())[1:]) + 1)
    el = np.argwhere(act); ne = len(el)
    print("grid", n, "active elements", ne, flush=True)
    nn = n + 1
    corner = np.array([[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0], [0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]])
    nid = ((el[:, None] + corner[None]) * np.array([nn[1] * nn[2], nn[2], 1])).sum(-1)
    un, inv = np.unique(nid, return_inverse=True); inv = inv.reshape(ne, 8)
    nodes = np.stack([un // (nn[1] * nn[2]), (un // nn[2]) % nn[1], un % nn[2]], 1) * H + lo
    edof = (inv[:, :, None] * 3 + np.arange(3)).reshape(ne, 24); nd = 3 * len(un)
    fixed = np.repeat(nodes[:, 1] < 0.01, 3)
    # loads: one per hanging slab, about 0.85 m apart, taken at the locally lowest texel
    c = np.nonzero((N[:, 1] < -0.45) & (P[:, 1] > 2.4) & (P[:, 2] > -4.4))[0]
    c = c[np.argsort(P[c, 1] + 0.25 * np.random.default_rng(3).random(len(c)))]
    pts = []
    for q in c[::3]:
        if all(np.sum((P[q] - p) ** 2) > 0.95 ** 2 for p in pts):
            pts.append(P[q])
    pts = np.array(pts)
    F = np.zeros(nd)
    dn, jn = cKDTree(nodes).query(pts, k=8)
    for q in range(len(pts)):
        F[jn[q] * 3 + 1] -= 1 / 8
        F[jn[q] * 3 + 0] += 0.02 * np.sin(q * 2.4)      # small sideways load, so it braces
        F[jn[q] * 3 + 2] += 0.02 * np.cos(q * 2.4)
    F[fixed] = 0
    print("loads", len(pts), flush=True)
    K, S, _ = ke_h8()
    # density filter (1.6 voxels)
    off = np.array([o for o in np.ndindex(3, 3, 3)]) - 1
    wts = np.maximum(1.7 - np.linalg.norm(off, axis=1), 0)
    full = np.full(n, -1); full[tuple(el.T)] = np.arange(ne)
    pad = np.pad(full, 1, constant_values=-1)
    nb = np.stack([pad[tuple((el + 1 + o).T)] for o in off], 1); wn = np.where(nb >= 0, wts, 0.0); wsum = wn.sum(1)
    filt = lambda v: (np.where(nb >= 0, v[nb], 0) * wn).sum(1) / wsum
    free = ~fixed
    u = np.zeros(nd); dv = np.full(ne, VOL); penal = 1.5
    diagK = np.diag(K)
    for it in range(ITERS):
        rho = filt(dv); E = 1e-4 + rho ** penal * (1 - 1e-4)
        M = np.bincount(edof.ravel(), (E[:, None] * diagK).ravel(), nd); M[fixed] = 1
        A = lambda v: np.where(free, np.bincount(edof.ravel(), ((v[edof] @ K) * E[:, None]).ravel(), nd), 0)
        r = F - A(u); zz = r / M; p = zz.copy(); rz = r @ zz; f0 = np.linalg.norm(F)
        for cg in range(900):
            Ap = A(p); al = rz / (p @ Ap); u += al * p; r -= al * Ap
            if np.linalg.norm(r) < 2e-3 * f0:
                break
            zz = r / M; rn = r @ zz; p = zz + rn / rz * p; rz = rn
        ue = u[edof]; ce = np.sum((ue @ K) * ue, 1)
        dc = filt(penal * np.maximum(rho, 1e-3) ** (penal - 1) * ce)
        a, b = 1e-12, dc.max() * 1e6
        while (b - a) / (a + b) > 1e-4:
            m = np.sqrt(a * b)
            nw = np.clip(dv * np.sqrt(dc / m), np.maximum(dv - 0.2, 0.0), np.minimum(dv + 0.2, 1.0))
            a, b = (m, b) if nw.mean() > VOL else (a, m)
        ch = np.abs(nw - dv).max(); dv = nw; penal = min(3.2, penal + 0.07)
        if it % 5 == 0 or it == ITERS - 1:
            print(f"it {it} cg {cg} compliance {F @ u:.4g} change {ch:.2f}", flush=True)
    rho = filt(dv)
    sig = (ue @ S.T) * E[:, None]
    T = np.zeros((ne, 3, 3)); T[:, 0, 0], T[:, 1, 1], T[:, 2, 2] = sig[:, 0], sig[:, 1], sig[:, 2]
    T[:, 0, 1] = T[:, 1, 0] = sig[:, 3]; T[:, 1, 2] = T[:, 2, 1] = sig[:, 4]; T[:, 0, 2] = T[:, 2, 0] = sig[:, 5]
    w, V = np.linalg.eigh(T); k = np.argmax(np.abs(w), 1)
    dirv = V[np.arange(ne), :, k]; work = np.abs(w[np.arange(ne), k])
    np.savez(args.out + "/c4_solution.npz", h=H, el=el, rho=rho, lo=lo, n=n, dirv=dirv, work=work)
    return finish(g, args, el, rho, lo, n, dirv, work, tree, N, P)


def finish(g, args, el, rho, lo, n, dirv, work, tree, N, P):
    h = float((np.load(os.environ["C4_SOLUTION"])["h"] if "h" in np.load(os.environ["C4_SOLUTION"]) else 0.13) if os.environ.get("C4_SOLUTION") else H)
    import fast_simplification as fs
    import trimesh
    from skimage.measure import marching_cubes
    vol = np.zeros(n + 4); vol[tuple((el + 2).T)] = rho
    # let the bone run on into the rock and the floor instead of ending in a rounded tip just short of them
    solid = np.zeros(n + 4, bool); solid[tuple((el + 2).T)] = True
    G = (np.argwhere(~solid) - 1.5) * h + lo; d, i = tree.query(G, workers=-1)
    inside = np.zeros(n + 4, bool); inside[~solid] = (np.sum((G - P[i]) * N[i], 1) < 0) & (d < 0.6)
    for _ in range(3):
        grown = ndimage.maximum_filter(vol, 3); vol = np.where(inside, np.maximum(vol, grown * 0.97), vol)
    vol[:, :2] = vol[:, 2:3]
    up = 4
    v = ndimage.zoom(vol, up, order=1); v = ndimage.gaussian_filter(v, 1.6)
    V, Fc, _, _ = marching_cubes(v, 0.36, spacing=(h * (n[0] + 3) / (v.shape[0] - 1),) * 3)
    V = V + lo - 1.5 * h
    m = trimesh.Trimesh(V, Fc[:, ::-1], process=True)
    comps = m.split(only_watertight=False); m = trimesh.util.concatenate([c for c in comps if len(c.faces) > 1500])
    trimesh.smoothing.filter_taubin(m, 0.5, -0.52, 24)
    vs, f = fs.simplify(m.vertices.astype(np.float32), m.faces.astype(np.uint32), target_count=70000)
    m = trimesh.Trimesh(vs, f, process=True)
    if m.volume < 0:
        m.invert()
    vs = np.asarray(m.vertices, np.float32); vn = np.asarray(m.vertex_normals, np.float32)
    keep = vs[m.faces].min(1)[:, 1] > -0.4
    _, j = cKDTree(el * h + lo + 0.5 * h).query(vs, k=6)
    ref = dirv[j[:, 0]]; dd = dirv[j] * np.sign(np.sum(dirv[j] * ref[:, None], -1, keepdims=True)); dm = dd.mean(1); dm /= np.linalg.norm(dm, axis=1, keepdims=True) + 1e-9
    wk = work[j].mean(1); wk = np.clip(wk / np.percentile(wk, 97), 0, 1)
    dr, _ = tree.query(vs)
    print("rib tris", keep.sum(), "bbox", vs.min(0), vs.max(0))
    g.add_mesh("Ribs", vs, vn, np.asarray(m.faces)[keep], uv=np.stack([dr, wk], 1), col=np.concatenate([dm * 0.5 + 0.5, wk[:, None]], 1))
    return dict(use_lichen=False, c_glow=0.05)
