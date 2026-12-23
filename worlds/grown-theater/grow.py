#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy"]
# ///
"""Grown-theater rib generator: ribs grown on an icosahedral quasicrystal scaffold, swept into tubes, written as a PRIM_world glb.

  worlds/grown-theater/grow.py --variant A-dense-strict --out out/A.glb       # one variant (see VARIANTS)
  worlds/grown-theater/grow.py --all --outdir out                              # every variant, plus stats json
  worlds/grown-theater/grow.py --checks                                        # quasicrystal construction checks only

Pipeline (all deterministic from the variant's seed; coordinates metres, +Y up, screen wall at -Z, spawn at the origin facing -Z):
 1. scaffold: quasicrystal.generate(): AKN point set, 6 edge directions (the six 5-fold axes), one edge length. Rotated so a
    5-fold axis points (almost) up, centred above the viewers.
 2. fields: allowed region (ceiling layer + wall corridors, minus a keep-out hull around the viewers->screen sightlines, nothing
    near the screen wall), density rho(x,y,z) (high overhead at the back, zero toward the screen).
 3. growth: greedy path-merging tree. Roots at the floor edge of the wall corridors; attractors sampled from rho in the canopy; each
    attractor is joined to the existing tree by the cheapest scaffold path (cost = length x per-edge wobble x direction weight,
    sink cost adds beta x distance-to-root: beta=0 wanders like a minimum spanning tree, beta=1 runs straight to a root).
 4. cellular automaton on the scaffold graph: node birth (>= bmin live neighbours, probability infill x rho), then edge birth between
    live nodes (probability loop x rho^2), then decay of lone twigs. Where it is dense the full vertex stars of the scaffold appear.
 5. thickness: pipe model (parent area = sum of child areas, exponent murray), twig radius r0, capped at rmax.
 6. geometry: optional smooth displacement + mid-edge bend (organic), tubes with per-end radius, icosahedral joints at branch points
    and tips; flat shading-free (smooth normals), one glTF mesh.
"""
import argparse, heapq, json, sys, time
from pathlib import Path
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import quasicrystal as qc
from glb_out import Glb, H, X0, X1, Z0, Z1, SCREEN_W, SCREEN_H, SCREEN_Y, SCREEN_Z

BASE = dict(
    seed=1, edge=0.5, tilt=12.0, azimuth=0.0, center=(0.0, 3.1, 0.4),  # 5-fold axis tilted toward +Z by `tilt` degrees, spun by azimuth
    ycan=2.45, corridor=0.8, fade_z0=-4.4, fade_z1=3.0, rho_min=0.04, keep_margin=0.30,
    roots="sides", n_roots=8, n_attr=420, attr_pow=1.5, wobble=0.35, beta=0.6, dir_vert=0.8,
    infill=0.5, bmin=2, gens=3, loop=0.7, decay=0.3,
    r0=0.016, murray=3.0, rmax=0.13, organic=0.0, bend=0.0, smooth=0.0, nucleus=1.0, nuc_sigma=1.8, max_tris=150000)

VARIANTS = {
    # dense and strict: straight rods on the scaffold (no smoothing, no displacement), full stars around the nucleus
    "A-dense-strict": dict(seed=11, edge=0.45, tilt=0.0, azimuth=0.0, ycan=2.7, n_roots=8, n_attr=900, infill=0.95, loop=1.0, bmin=1, gens=5, nuc_sigma=2.4,
                           wobble=0.25, beta=0.7, r0=0.012, smooth=0.0, organic=0.0, bend=0.0),
    # organic: curved Hermite trunks through the scaffold nodes, nodes displaced by a smooth field, bent loop struts
    "B-organic": dict(seed=22, edge=0.55, tilt=15.0, azimuth=20.0, ycan=2.7, n_roots=8, n_attr=600, infill=0.55, loop=0.55, bmin=2, gens=4, nuc_sigma=2.0,
                      wobble=0.55, beta=0.45, r0=0.014, smooth=0.95, organic=0.14, bend=0.06),
    # sparse: few attractors, little infill; the trunk-to-twig hierarchy dominates, a small star nucleus
    "C-sparse": dict(seed=33, edge=0.75, tilt=0.0, azimuth=10.0, ycan=2.7, n_roots=6, n_attr=130, infill=0.15, loop=0.2, bmin=2, gens=3, nuc_sigma=1.3,
                     wobble=0.5, beta=0.55, r0=0.013, smooth=0.85, organic=0.04, bend=0.02),
    # different roots: all from the back wall, axis tilted the other way, half-smoothed
    "D-back-roots": dict(seed=44, edge=0.5, tilt=-14.0, azimuth=-15.0, ycan=2.7, roots="back", n_roots=7, n_attr=700, infill=0.6, loop=0.7, bmin=1, gens=4, nuc_sigma=2.2,
                         wobble=0.4, beta=0.5, r0=0.013, smooth=0.6, organic=0.07, bend=0.03),
    # hybrid: A's dense nucleus and axis, but the growing struts curve (Hermite through the scaffold nodes) while the mature loop struts stay straight
    "F-hybrid": dict(seed=66, edge=0.45, tilt=0.0, azimuth=0.0, ycan=2.7, n_roots=8, n_attr=900, infill=0.9, loop=1.0, bmin=1, gens=5, nuc_sigma=2.4,
                     wobble=0.4, beta=0.55, r0=0.012, smooth=0.95, organic=0.0, bend=0.0),
    # very subdued: thin, sparse, concentrated over the back third, small nucleus far back
    "E-subdued": dict(seed=55, edge=0.6, tilt=10.0, center=(0.0, 3.2, 2.6), fade_z0=-0.5, fade_z1=3.8, ycan=2.95, n_roots=4, n_attr=90, infill=0.12, loop=0.25, bmin=2, gens=3,
                      nuc_sigma=1.2, wobble=0.45, beta=0.6, r0=0.008, rmax=0.06, smooth=0.8, organic=0.05, bend=0.03),
}


def smoothstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def rot_from_to(a, b):
    a, b = a / np.linalg.norm(a), b / np.linalg.norm(b)
    v = np.cross(a, b); c = float(a @ b)
    if np.linalg.norm(v) < 1e-12:
        return np.eye(3)
    K = np.array([[0, -v[2], v[1]], [v[2], 0, -v[0]], [-v[1], v[0], 0]])
    return np.eye(3) + K + K @ K / (1 + c)


def rot_axis(ax, ang):
    ax = ax / np.linalg.norm(ax)
    K = np.array([[0, -ax[2], ax[1]], [ax[2], 0, -ax[0]], [-ax[1], ax[0], 0]])
    return np.eye(3) + np.sin(ang) * K + (1 - np.cos(ang)) * K @ K


def keepout_hull(margin):
    """Convex hull of the viewing area and the screen, returned as a membership test (p -> inside the hull grown by margin)."""
    from scipy.spatial import ConvexHull
    pts = [(x, y, z) for x in (-2.6, 0, 2.6) for z in (-0.5, 2.3, 4.8) for y in (0.9, 1.8)]
    pts += [(x, y, SCREEN_Z) for x in (-SCREEN_W / 2 - 0.1, 0, SCREEN_W / 2 + 0.1) for y in (SCREEN_Y - SCREEN_H / 2 - 0.1, SCREEN_Y, SCREEN_Y + SCREEN_H / 2 + 0.1)]
    eq = ConvexHull(np.array(pts, float)).equations
    return lambda p: (p @ eq[:, :3].T + eq[:, 3]).max(1) <= margin


def make_fields(P):
    keep = keepout_hull(P["keep_margin"])
    def rho(p):
        zf = smoothstep(P["fade_z0"], P["fade_z1"], p[:, 2])
        yf = 0.45 + 0.55 * smoothstep(P["ycan"], 3.4, p[:, 1])
        base = zf ** 1.5 * yf
        # "nucleus": a mature patch around the scaffold's fully symmetric vertex, so a complete star complex exists there
        d = np.linalg.norm(p - np.array(P["center"]), axis=1)
        return np.maximum(base, P["nucleus"] * 0.95 * np.exp(-(d / P["nuc_sigma"]) ** 2))
    return keep, rho


def build(P, log=print):
    t0 = time.time()
    rng = np.random.default_rng(P["seed"])
    # --- 1. scaffold -------------------------------------------------------------------------------------------------------
    up = np.array([0.0, np.cos(np.radians(P["tilt"])), np.sin(np.radians(P["tilt"]))])
    R = rot_axis(up, np.radians(P["azimuth"])) @ rot_from_to(qc.UNIT_PAR[0], up)
    center = np.array(P["center"], float)
    q = qc.generate(P["edge"], lambda p: np.linalg.norm(p, axis=1) < 10.5)
    pos = q["pos"] @ R.T + center
    n_all = len(pos)
    box = (pos[:, 0] > X0 + 0.1) & (pos[:, 0] < X1 - 0.1) & (pos[:, 2] > Z0 + 0.1) & (pos[:, 2] < Z1 - 0.1) & (pos[:, 1] > 0.05) & (pos[:, 1] < H - 0.04)
    keep, rho_f = make_fields(P)
    rho = rho_f(pos)
    inkeep = keep(pos)
    canopy = box & (pos[:, 1] >= P["ycan"]) & (rho > P["rho_min"]) & ~inkeep
    corridor = box & ((np.abs(pos[:, 0]) > 4.0 - P["corridor"]) | (pos[:, 2] > Z1 - P["corridor"])) & ~inkeep & (pos[:, 2] > -2.2)
    allowed = canopy | corridor
    # adjacency over allowed nodes
    E = q["edges"]; ED = q["edge_dir"]
    ok = allowed[E[:, 0]] & allowed[E[:, 1]]
    E, ED = E[ok], ED[ok]
    nE = len(E)
    wob = np.exp(P["wobble"] * rng.normal(size=nE))
    dirw = np.ones(6)
    # the axis most aligned with +Y is cheaper (trunks climb along it); the other five are the "ribs"
    dirw[int(np.argmax(np.abs((qc.UNIT_PAR @ R.T)[:, 1])))] = P["dir_vert"]
    elen = np.full(nE, P["edge"])
    ecost = elen * wob * dirw[ED]
    adj = [[] for _ in range(n_all)]
    for e, (a, b) in enumerate(E):
        adj[a].append((b, e)); adj[b].append((a, e))
    log(f"scaffold: {n_all} vertices in the 10.5 m ball, {int(allowed.sum())} allowed, {nE} allowed edges ({time.time() - t0:.1f}s)")
    # --- 3. growth ---------------------------------------------------------------------------------------------------------
    # connected component of allowed nodes reachable from the canopy
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components
    ncomp, lab = connected_components(coo_matrix((np.ones(nE), (E[:, 0], E[:, 1])), shape=(n_all, n_all)), directed=False)
    can_ids = np.where(canopy & (pos[:, 1] > P["ycan"] + 0.25))[0]
    main = np.bincount(lab[can_ids], minlength=ncomp).argmax()  # the component holding most canopy nodes
    inmain = lab == main
    cand_roots = np.where(corridor & (pos[:, 1] < 0.9) & inmain)[0]
    if P["roots"] == "sides":
        sel = cand_roots[(np.abs(pos[cand_roots, 0]) > 3.0)]
        targets = [(sx * 3.8, z) for z in np.linspace(-1.0, 5.2, max(P["n_roots"] // 2, 1)) for sx in (-1, 1)]
    elif P["roots"] == "back":
        sel = cand_roots[pos[cand_roots, 2] > 4.9]
        targets = [(x, 5.85) for x in np.linspace(-3.4, 3.4, P["n_roots"])]
    else:
        raise SystemExit("unknown roots mode")
    roots = []
    for tx, tz in targets:
        if len(sel) == 0:
            break
        d = np.hypot(pos[sel, 0] - tx, pos[sel, 2] - tz)
        # prefer a root that has a connected climb: pick the nearest few and test reachability to the canopy later
        for j in np.argsort(d)[:6]:
            if int(sel[j]) not in roots:
                roots.append(int(sel[j])); break
    cn = np.where(canopy & (pos[:, 1] > P["ycan"] + 0.25) & inmain)[0]
    prob = rho[cn] ** P["attr_pow"]; prob /= prob.sum()
    attr = rng.choice(cn, size=min(P["n_attr"], len(cn)), replace=False, p=prob)
    parent = {r: -1 for r in roots}
    rdist = {r: 0.0 for r in roots}
    tree_edge = {}  # (a,b) sorted -> scaffold edge id
    beta = P["beta"]
    nattach = 0
    for a in attr:
        a = int(a)
        if a in parent:
            continue
        dist = {a: 0.0}; prev = {}; heap = [(0.0, a)]; best = (1e18, None)
        while heap:
            d, u = heapq.heappop(heap)
            if d > dist.get(u, 1e18) + 1e-12:
                continue
            if d >= best[0]:
                break
            if u in parent:
                tot = d + beta * rdist[u]
                if tot < best[0]:
                    best = (tot, u)
                continue
            for v, e in adj[u]:
                nd = d + ecost[e]
                if nd < dist.get(v, 1e18):
                    dist[v] = nd; prev[v] = (u, e); heapq.heappush(heap, (nd, v))
        if best[1] is None:
            continue
        u = best[1]
        chain = []
        while u != a:
            pu, e = prev[u]; chain.append((u, pu, e)); u = pu
        for (child_side, new_side, e) in chain:  # child_side is already in the tree, new_side joins it
            parent[new_side] = child_side
            rdist[new_side] = rdist[child_side] + P["edge"]
            tree_edge[(min(child_side, new_side), max(child_side, new_side))] = e
        nattach += 1
    # prune roots that grew nothing
    children = {}
    for c, p in parent.items():
        if p >= 0:
            children.setdefault(p, []).append(c)
    roots = [r for r in roots if r in children]
    log(f"growth: {len(roots)} live roots, {len(parent)} tree nodes, {nattach}/{len(attr)} attractors attached ({time.time() - t0:.1f}s)")
    # --- 4. cellular automaton ---------------------------------------------------------------------------------------------
    live = set(parent.keys())
    extra = {}  # (a,b) -> scaffold edge id : non-tree struts (loops)
    cmask = canopy
    for g in range(P["gens"]):
        born = []
        cnt = {}
        for u in live:
            for v, e in adj[u]:
                if v not in live and cmask[v]:
                    cnt[v] = cnt.get(v, 0) + 1
        for v, c in cnt.items():
            if c >= P["bmin"] and rng.random() < P["infill"] * rho[v] * min(1.0, c / 3.0):
                born.append(v)
        for v in born:
            nb = [(u, e) for u, e in adj[v] if u in live]
            if not nb:
                continue
            u, e = nb[int(rng.integers(len(nb)))]
            live.add(v)
            parent[v] = u
            rdist[v] = rdist[u] + P["edge"]
            tree_edge[(min(u, v), max(u, v))] = e
        log(f"  CA gen {g}: {len(born)} born")
    for e in range(nE):
        a, b = int(E[e, 0]), int(E[e, 1])
        key = (min(a, b), max(a, b))
        if a in live and b in live and key not in tree_edge and key not in extra:
            if rng.random() < P["loop"] * (0.5 * (rho[a] + rho[b])):
                extra[key] = e
    # decay: drop lone twigs (leaf infill nodes with no extra edges), probability decay, never an attractor
    attr_set = set(int(x) for x in attr)
    deg_extra = {}
    for (a, b) in extra:
        deg_extra[a] = deg_extra.get(a, 0) + 1; deg_extra[b] = deg_extra.get(b, 0) + 1
    kids = {}
    for c, p in parent.items():
        if p >= 0:
            kids.setdefault(p, []).append(c)
    dropped = 0
    for v in list(parent.keys()):
        if v in attr_set or v in roots or kids.get(v) or deg_extra.get(v):
            continue
        if rng.random() < P["decay"] * (1 - rho[v]):
            p = parent.pop(v); live.discard(v); tree_edge.pop((min(p, v), max(p, v)), None); dropped += 1
    log(f"  decay dropped {dropped}; {len(live)} live nodes, {len(tree_edge)} tree edges, {len(extra)} loop struts ({time.time() - t0:.1f}s)")
    # --- 5. thickness (pipe model) -----------------------------------------------------------------------------------------
    kids = {}
    for c, p in parent.items():
        if p >= 0:
            kids.setdefault(p, []).append(c)
    order = sorted(parent.keys(), key=lambda n: -rdist[n])
    rad = {}
    m = P["murray"]
    for v in order:
        ch = kids.get(v)
        rad[v] = P["r0"] if not ch else max(P["r0"], min(P["rmax"], (sum(rad[c] ** m for c in ch)) ** (1 / m)))
    return dict(P=P, pos=pos, parent=parent, kids=kids, rad=rad, tree_edge=tree_edge, extra=extra, E=E, ED=ED, R=R, center=center,
                roots=roots, rho=rho, keep=keep, adj=adj, canopy=canopy, qc=q, attr=attr, rng=rng, t0=t0)


def displace(p, P, rng_seed):
    """Smooth vector displacement field (a few sines), amplitude P.organic * edge."""
    if P["organic"] <= 0:
        return p
    r = np.random.default_rng(rng_seed + 777)
    out = np.zeros_like(p)
    for _ in range(4):
        k = r.normal(size=3); k *= (2 * np.pi / r.uniform(1.4, 3.2)) / np.linalg.norm(k)
        ph = r.uniform(0, 2 * np.pi, 3); amp = r.normal(size=3); amp /= np.linalg.norm(amp)
        out += np.sin(p @ k + ph[0])[:, None] * amp[None] * 0.5
    return p + out * P["organic"] * P["edge"] * 1.4


def ico():
    t = (1 + 5 ** 0.5) / 2
    v = np.array([(-1, t, 0), (1, t, 0), (-1, -t, 0), (1, -t, 0), (0, -1, t), (0, 1, t), (0, -1, -t), (0, 1, -t), (t, 0, -1), (t, 0, 1), (-t, 0, -1), (-t, 0, 1)], float)
    v /= np.linalg.norm(v, axis=1)[:, None]
    f = np.array([(0, 11, 5), (0, 5, 1), (0, 1, 7), (0, 7, 10), (0, 10, 11), (1, 5, 9), (5, 11, 4), (11, 10, 2), (10, 7, 6), (7, 1, 8),
                  (3, 9, 4), (3, 4, 2), (3, 2, 6), (3, 6, 8), (3, 8, 9), (4, 9, 5), (2, 4, 11), (6, 2, 10), (8, 6, 7), (9, 8, 1)])
    return v, f


def sweep(G, P):
    """Mesh: tube segments (two per edge when bend>0) + joints. Returns pos, nrm, idx, stats."""
    pos0, rad, parent = G["pos"], G["rad"], G["parent"]
    nodes = sorted(parent.keys())
    nid = {n: i for i, n in enumerate(nodes)}
    pn = displace(pos0[nodes], P, P["seed"])
    bad = G["keep"](pn)  # a displaced node that would enter the keep-out hull stays where the scaffold put it
    pn[bad] = pos0[nodes][bad]
    rr = np.array([rad[n] for n in nodes])
    segs = []  # (a_idx, b_idx, ra, rb)
    for c, p in parent.items():
        if p >= 0:
            segs.append((nid[p], nid[c], rad[p], rad[c]))
    for (a, b), e in G["extra"].items():
        r = max(P["r0"] * 0.8, 0.5 * min(rad[a], rad[b]))
        segs.append((nid[a], nid[b], r, r))
    rng = np.random.default_rng(P["seed"] + 5)
    S = []  # p0, p1, r0, r1
    kids = G["kids"]
    sm = P["smooth"]
    nsub = 3 if sm > 0 else 1
    for a, b, ra, rb in segs:
        pa, pb = pn[a], pn[b]
        pts = [pa]
        if sm > 0 and nodes[a] in parent and parent.get(nodes[b]) == nodes[a]:
            # tree strut p->c: Hermite tangents from the grandparent -> child and parent -> main grandchild
            n_p, n_c = nodes[a], nodes[b]
            gp = parent.get(n_p, -1)
            t0 = (pb - pn[nid[gp]]) / 2 if gp >= 0 else pb - pa
            ch = kids.get(n_c)
            t1 = (pn[nid[max(ch, key=lambda k: G["rad"][k])]] - pa) / 2 if ch else pb - pa
            t0 = sm * t0 + (1 - sm) * (pb - pa); t1 = sm * t1 + (1 - sm) * (pb - pa)
            for k in range(1, nsub):
                t = k / nsub
                h00, h10, h01, h11 = 2 * t**3 - 3 * t**2 + 1, t**3 - 2 * t**2 + t, -2 * t**3 + 3 * t**2, t**3 - t**2
                pts.append(h00 * pa + h10 * t0 + h01 * pb + h11 * t1)
        elif P["bend"] > 0:
            d = pb - pa; L = np.linalg.norm(d); d = d / L
            s_ = np.cross(d, rng.normal(size=3)); s_ /= np.linalg.norm(s_)
            pts.append((pa + pb) / 2 + s_ * rng.normal() * P["bend"] * L)
        pts.append(pb)
        rs = [ra + (rb - ra) * (np.linalg.norm(q - pa) / max(1e-9, sum(np.linalg.norm(pts[i + 1] - pts[i]) for i in range(len(pts) - 1)))) for q in pts]
        cum = np.cumsum([0] + [np.linalg.norm(pts[i + 1] - pts[i]) for i in range(len(pts) - 1)]); rs = ra + (rb - ra) * cum / cum[-1]
        for i in range(len(pts) - 1):
            S.append((pts[i], pts[i + 1], rs[i], rs[i + 1]))
    for st in G.get("stubs", []):  # extra tubes (roots sunk into the rock): (p0, p1, r0, r1)
        S.append(tuple(st))
    P0 = np.array([s[0] for s in S]); P1 = np.array([s[1] for s in S]); R0 = np.array([s[2] for s in S]); R1 = np.array([s[3] for s in S])
    d = P1 - P0; d /= np.linalg.norm(d, axis=1)[:, None]
    h = np.where(np.abs(d[:, 1:2]) < 0.9, [[0, 1, 0]], [[1, 0, 0]])
    u = np.cross(d, h); u /= np.linalg.norm(u, axis=1)[:, None]
    w = np.cross(d, u)
    pos_l, nrm_l, idx_l = [], [], []
    base = 0
    rmx = np.maximum(R0, R1)
    for sides, sel in ((5, rmx < 0.022), (6, (rmx >= 0.022) & (rmx < 0.045)), (8, (rmx >= 0.045) & (rmx < 0.09)), (10, rmx >= 0.09)):
        ii = np.where(sel)[0]
        if not len(ii):
            continue
        th = (np.arange(sides) + 0.5 * (sides % 2 == 0)) * 2 * np.pi / sides
        ring = np.cos(th)[None, :, None] * u[ii, None, :] + np.sin(th)[None, :, None] * w[ii, None, :]  # (m,sides,3)
        v0 = P0[ii, None, :] + ring * R0[ii, None, None]; v1 = P1[ii, None, :] + ring * R1[ii, None, None]
        m = len(ii)
        pos_l += [v0.reshape(-1, 3), v1.reshape(-1, 3)]; nrm_l += [ring.reshape(-1, 3), ring.reshape(-1, 3)]
        k = np.arange(sides); k1 = (k + 1) % sides
        a = (np.arange(m)[:, None] * sides + k[None]); b = (np.arange(m)[:, None] * sides + k1[None])
        o1 = base + m * sides
        tri = np.stack([base + a, base + b, o1 + b, base + a, o1 + b, o1 + a], -1).reshape(-1, 3)
        idx_l.append(tri); base += 2 * m * sides
    # joints: icosahedron at nodes with >=3 incident struts or leaves, radius 1.05 x the largest incident radius
    inc = np.zeros(len(nodes), int)
    for a, b, ra, rb in segs:
        inc[a] += 1; inc[b] += 1
    jr = np.zeros(len(nodes))
    for a, b, ra, rb in segs:
        jr[a] = max(jr[a], ra); jr[b] = max(jr[b], rb)
    ji = np.where((inc >= 3) | (inc == 1))[0]
    iv, itf = ico()
    jp = (pn[ji, None, :] + iv[None] * (jr[ji] * 1.12)[:, None, None]).reshape(-1, 3)
    jn = np.tile(iv, (len(ji), 1))
    jt = (itf[None] + base + (np.arange(len(ji)) * 12)[:, None, None]).reshape(-1, 3)
    pos_l.append(jp); nrm_l.append(jn); idx_l.append(jt)
    pos = np.vstack(pos_l); nrm = np.vstack(nrm_l); idx = np.vstack(idx_l)
    stats = dict(segments=len(S), joints=int(len(ji)), triangles=int(len(idx)), vertices=int(len(pos)))
    return pos, nrm, idx, stats, pn, nodes


def verify(G, pn, nodes, P):
    """Constraint and geometry checks on the final node positions (after displacement)."""
    keep = G["keep"]
    parent = G["parent"]; rad = G["rad"]
    ids = {n: i for i, n in enumerate(nodes)}
    out = {}
    out["nodes"] = len(nodes)
    out["nodes_in_keepout_hull(margin %.2f)" % P["keep_margin"]] = int(keep(pn).sum())
    out["min_z_of_any_node"] = round(float(pn[:, 2].min()), 3)
    low = pn[:, 1] < 2.2
    out["nodes_below_2.2m"] = int(low.sum())
    out["low_nodes_not_at_a_side_or_back_wall(|x|>2.9 or z>4.9)"] = int((low & ~((np.abs(pn[:, 0]) > 2.9) | (pn[:, 2] > 4.9))).sum())
    rl = np.array([rad[n] for n in nodes])
    out["radius_cm_twig_min_max"] = (round(float(rl.min() * 100), 2), round(float(rl.max() * 100), 2))
    out["radius_cm_max_below_2.2m"] = round(float((rl[low].max() if low.any() else 0) * 100), 2)
    # direction deviation of struts from the scaffold direction (after displacement)
    dev = []
    for c, p in parent.items():
        if p >= 0:
            a, b = ids[p], ids[c]
            v1 = pn[b] - pn[a]; v0 = G["pos"][c] - G["pos"][p]
            dev.append(np.degrees(np.arccos(np.clip(v1 @ v0 / np.linalg.norm(v1) / np.linalg.norm(v0), -1, 1))))
    out["strut_direction_deviation_deg(mean,max)"] = (round(float(np.mean(dev)), 2), round(float(np.max(dev)), 2)) if dev else (0, 0)
    # vertex degree distribution of the final rib graph (stars)
    deg = {}
    for c, p in parent.items():
        if p >= 0:
            deg[c] = deg.get(c, 0) + 1; deg[p] = deg.get(p, 0) + 1
    for (a, b) in G["extra"]:
        deg[a] = deg.get(a, 0) + 1; deg[b] = deg.get(b, 0) + 1
    h = np.bincount(list(deg.values()))
    out["rib_graph_degree_hist(deg:count)"] = {int(i): int(c) for i, c in enumerate(h) if c}
    out["nodes_degree>=6 (star-like)"] = int(sum(1 for v in deg.values() if v >= 6))
    dens = np.array([G["rho"][n] for n in nodes])
    out["fraction_of_nodes_at_z>0"] = round(float((pn[:, 2] > 0).mean()), 3)
    zs = np.histogram(pn[:, 2], bins=[-6, -3, 0, 2, 4, 6])[0]
    out["nodes_per_z_band[-6,-3,0,2,4,6]"] = [int(x) for x in zs]
    return out


def run(name, over, outdir, log=print):
    P = dict(BASE); P.update(over)
    t = time.time()
    G = build(P, log)
    pos, nrm, idx, st, pn, nodes = sweep(G, P)
    V = verify(G, pn, nodes, P)
    g = Glb("worlds/grown-theater/grow.py")
    mat = 0
    rib = g.mesh("Ribs", pos, nrm, idx, 4)  # material index fixed after build_room (Rib is 5th: Floor,Wall,Ceiling,Screen,Dark,Rib => 5)
    g.mats.clear()
    g.build_room(rib, {"variant": name, "params": {k: (list(v) if isinstance(v, tuple) else v) for k, v in P.items()}})
    g.meshes[rib]["primitives"][0]["material"] = 5
    out = Path(outdir) / f"{name}.glb"
    out.parent.mkdir(parents=True, exist_ok=True)
    size = g.write(out, f"grown-theater {name}")
    res = dict(variant=name, params={k: (list(v) if isinstance(v, tuple) else v) for k, v in P.items()}, mesh=st, checks=V, glb_bytes=size, seconds=round(time.time() - t, 1))
    (Path(outdir) / f"{name}.json").write_text(json.dumps(res, indent=1, default=str))
    log(f"{name}: {st['triangles']} rib triangles, {size / 1e6:.2f} MB, {res['seconds']}s")
    for k, v in V.items():
        log(f"    {k}: {v}")
    if st["triangles"] > P["max_tris"]:
        log(f"    WARNING: over the {P['max_tris']} triangle budget")
    return res


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--variant"); ap.add_argument("--all", action="store_true"); ap.add_argument("--out"); ap.add_argument("--outdir", default="out")
    ap.add_argument("--checks", action="store_true"); ap.add_argument("--set", action="append", default=[], help="override a parameter, key=json")
    a = ap.parse_args()
    if a.checks:
        q = qc.generate(0.5, lambda p: np.linalg.norm(p, axis=1) < 5)
        res = qc.checks(q)
        sys.exit(0)
    over = {k: json.loads(v) for k, v in (s.split("=", 1) for s in a.set)}
    names = list(VARIANTS) if a.all else [a.variant]
    for n in names:
        o = dict(VARIANTS[n]); o.update(over)
        run(n, o, a.outdir if not a.out else str(Path(a.out).parent))
