"""Icosahedral quasicrystal (Ammann-Kramer-Neri point set) by cut-and-project from Z^6.

Physical space E|| is spanned by the six five-fold axes of an icosahedron, (0,+-1,phi) and cyclic permutations
(one of each +-pair); perpendicular space E-perp by their Galois conjugates (phi -> -1/phi). A lattice point n in Z^6
is a vertex when its perpendicular image lies in the window, the rhombic triacontahedron that is the projection of the
unit hypercube (a zonotope with the six conjugate vectors as generators). Two vertices n, n+e_i are joined by an edge
(strip-projection rule). Every edge is a copy of one of six vectors of the same length, so edge lengths take ONE value.
"""
import numpy as np

PHI = (1 + 5 ** 0.5) / 2
_par = np.array([(0, 1, PHI), (0, -1, PHI), (1, PHI, 0), (-1, PHI, 0), (PHI, 0, 1), (PHI, 0, -1)], float)
_perp = np.array([(0, 1, -1 / PHI), (0, -1, -1 / PHI), (1, -1 / PHI, 0), (-1, -1 / PHI, 0), (-1 / PHI, 0, 1), (-1 / PHI, 0, -1)], float)
UNIT_PAR = _par / np.linalg.norm(_par, axis=1)[:, None]  # six unit 5-fold axes, rows
PERP = _perp / np.linalg.norm(_par, axis=1)[:, None]  # same scale as UNIT_PAR so [par;perp] is orthogonal

# window facets: normals are cross products of generator pairs; half-width = half the sum of |generator . normal|
_pairs = [(i, j) for i in range(6) for j in range(i + 1, 6)]
_nrm = np.array([np.cross(PERP[i], PERP[j]) for i, j in _pairs])
_nrm /= np.linalg.norm(_nrm, axis=1)[:, None]
_half = 0.5 * np.abs(PERP @ _nrm.T).sum(0)

DIRS = np.vstack([np.eye(6, dtype=int), -np.eye(6, dtype=int)])  # the 12 steps in Z^6 (step i and i+6 are opposite)


def in_window(n, shift):
    """n: (m,6) ints -> bool (m,)."""
    p = n @ PERP + shift  # (m,3) perpendicular image
    return np.all(np.abs(p @ _nrm.T) < _half, axis=1)


def generate(edge, region, shift=(1.3e-4, -0.7e-4, 0.9e-4), max_points=400000):
    """BFS from the origin over accepted lattice points. `region(p)` -> bool mask on physical positions (m,3) in
    quasicrystal coordinates (origin = the fully symmetric vertex, units metres). Returns dict with
    n (k,6) int, pos (k,3), edges (e,2) indices, edge_dir (e,) axis index 0..5."""
    shift = np.asarray(shift, float)
    seen = {(0,) * 6: 0}
    pts = [np.zeros(6, int)]
    frontier = [np.zeros(6, int)]
    assert in_window(np.zeros((1, 6), int), shift)[0]
    while frontier and len(pts) < max_points:
        f = np.array(frontier)
        cand = (f[:, None, :] + DIRS[None]).reshape(-1, 6)
        cand = np.unique(cand, axis=0)
        ok = in_window(cand, shift) & region(cand @ UNIT_PAR * edge)
        new = []
        for c in cand[ok]:
            t = tuple(c)
            if t not in seen:
                seen[t] = len(pts)
                pts.append(c)
                new.append(c)
        frontier = new
    n = np.array(pts)
    pos = n @ UNIT_PAR * edge
    idx = seen
    edges, edir = [], []
    for i, row in enumerate(n):
        for d in range(6):
            j = idx.get(tuple(row + DIRS[d]))
            if j is not None:
                edges.append((i, j))
                edir.append(d)
    return {"n": n, "pos": pos, "edges": np.array(edges), "edge_dir": np.array(edir), "edge_len": edge}


def _stars(q, mask):
    """Neighbour-direction sets (unit vectors, physical space) for the vertices in `mask`."""
    pos, edges = q["pos"], q["edges"]
    nb = [[] for _ in range(len(pos))]
    for a, b in edges:
        nb[a].append(pos[b] - pos[a])
        nb[b].append(pos[a] - pos[b])
    return {int(i): np.array(nb[i]) / q["edge_len"] for i in np.where(mask)[0]}


def _fingerprint(v):
    """Rotation-invariant (reflection too) fingerprint of a star: degree plus the sorted multiset of pair dot products."""
    d = np.round(np.sort((v @ v.T)[np.triu_indices(len(v), 1)]), 3)
    return (len(v), tuple(d))


def checks(q, report=print):
    """Construction checks; returns a dict of results."""
    from scipy.spatial import cKDTree
    out = {}
    G = np.vstack([UNIT_PAR.T, PERP.T])  # 6x6, rows are the physical axes then the perpendicular ones
    gram = G @ G.T
    out["row_orthogonality_max_offdiag"] = float(np.abs(gram - np.diag(np.diag(gram))).max())
    pos, edges = q["pos"], q["edges"]
    L = np.linalg.norm(pos[edges[:, 1]] - pos[edges[:, 0]], axis=1)
    out["edge_len_min_max"] = (round(float(L.min()), 6), round(float(L.max()), 6))
    r = np.linalg.norm(pos, axis=1)
    interior = r < 0.6 * r.max()
    out["n_vertices"], out["n_edges"] = len(pos), len(edges)
    stars = _stars(q, interior)
    deg = np.array([len(v) for v in stars.values()])
    out["degree_hist_interior"] = {int(k): int(v) for k, v in zip(*np.unique(deg, return_counts=True))}
    fps = {}
    for v in stars.values():
        fps[_fingerprint(v)] = fps.get(_fingerprint(v), 0) + 1
    out["distinct_vertex_stars_up_to_rotation"] = len(fps)
    out["top_star_fractions"] = [round(c / len(stars), 3) for c in sorted(fps.values(), reverse=True)[:6]]
    # five-fold: each interior star, rotated 72 degrees about a five-fold axis, must itself occur as a star (as a direction set)
    ax = UNIT_PAR[0]
    th = 2 * np.pi / 5
    K = np.array([[0, -ax[2], ax[1]], [ax[2], 0, -ax[0]], [-ax[1], ax[0], 0]])
    R = np.eye(3) + np.sin(th) * K + (1 - np.cos(th)) * K @ K
    def key(v):
        return frozenset(map(tuple, np.round(v, 3)))
    present = {key(v) for v in _stars(q, np.ones(len(pos), bool)).values()}
    sample = list(stars.values())[:400]
    out["stars_closed_under_72deg_rotation"] = float(np.mean([key(v @ R.T) in present for v in sample]))
    th2 = 0.9
    K2 = np.array([[0, -0.3, 0.2], [0.3, 0, -0.9], [-0.2, 0.9, 0]]); K2 /= 1.0
    R2 = np.eye(3) + np.sin(th2) * K2 + (1 - np.cos(th2)) * K2 @ K2
    R2 = np.linalg.qr(R2)[0]
    out["stars_closed_under_generic_rotation_control"] = float(np.mean([key(v @ R2.T) in present for v in sample]))
    # aperiodicity: overlap of the vertex set with itself shifted by a vertex difference d (1.0 would be a period)
    tree = cKDTree(pos)
    sub = pos[r < 0.35 * r.max()]
    cand = pos[(r < 6 * q["edge_len"]) & (r > 0.2)]
    cand = cand[np.random.default_rng(1).permutation(len(cand))[:400]]
    tol = 0.02 * q["edge_len"]
    ov = [float((tree.query(sub + d)[0] < tol).mean()) for d in cand]
    out["max_translation_overlap_fraction(1.0=periodic)"] = round(max(ov), 3)
    # diffraction: |S(k)|^2/N^2 at the strongest peak along a five-fold axis, at the five-fold-related axes, and along generic directions
    sub0 = sub - sub.mean(0)
    def S(k): return float(np.abs(np.exp(1j * sub0 @ k).sum()) ** 2) / len(sub0) ** 2
    ks = np.linspace(2.0, 25.0, 2300) / q["edge_len"] * 0.5
    kap = ks[int(np.argmax([S(k * UNIT_PAR[0]) for k in ks]))]
    out["bragg_kappa_rad_per_m"] = round(float(kap), 3)
    out["S_at_peak_on_six_fivefold_axes"] = [round(S(kap * u), 4) for u in UNIT_PAR]
    rng = np.random.default_rng(3)
    gen = []
    for _ in range(12):
        d = rng.normal(size=3); d /= np.linalg.norm(d)
        gen.append(S(kap * d))
    out["S_generic_directions_max"] = round(max(gen), 4)
    for k, v in out.items():
        report(f"  {k}: {v}")
    return out
