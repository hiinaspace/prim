#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification"]
# ///
"""Grown theater, iteration 2: a fractured theater/cave chamber (chamber.py) with the ribs regrown on its rock.

  worlds/grown-theater/grow2.py --variant T2-mixed-half --outdir glb2        # one variant (see VARIANTS)
  worlds/grown-theater/grow2.py --all --outdir glb2 --coarse                  # 0.15 m voxels, quick look

The growth rule is iteration 1's (grow.py: path-merging tree on the quasicrystal scaffold, cellular-automaton infill, pipe-model
thickness, Hermite-curved struts); what changed is the region it grows in:
  allowed nodes   scaffold vertices in a band inside the cavity, 0.12 to bmax m from the rock surface (field f of chamber.py), outside the
                  keep-out hull of the viewing area and its sightlines to the screen.
  density rho     surface interest: strongest on ceiling and side/back walls, zero where the chamber's protection mask is zero (screen wall,
                  1.2 m around the screen, floor), times a smooth random 'maturity' field (bare rock where it is low, mature growth where high).
  roots           on ledge tops (rock surface facing up), several metres apart; each root gets a stub sunk 0.25 m into the rock.
  trunk path      edge cost grows with distance from the surface, so trunks hug and bridge the relief.
  radius          pipe model, then capped by clearance to the rock so a tube never pokes through.
Optional leaf layer (variant T4): small folded cards at twig tips plus flat scale plates on the rock near the growth.
"""
import argparse, heapq, json, sys, time
from pathlib import Path
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import quasicrystal as qc
import grow
from grow import smoothstep, rot_from_to, rot_axis, keepout_hull, sweep
import chamber as chm
from glb_out import Glb, SCREEN_W, SCREEN_H, SCREEN_Y, SCREEN_Z

BASE = dict(grow.BASE)
BASE.update(chamber="mixed", edge=0.45, tilt=0.0, azimuth=0.0, center=(0.0, 3.0, 0.5), bmin=1, bmax=1.1, fmin=0.12, depthk=2.5,
            n_roots=12, n_attr=900, attr_pow=1.0, wobble=0.4, beta=0.55, dir_vert=0.9, infill=0.9, loop=1.0, gens=5, decay=0.3,
            r0=0.014, murray=2.5, rmax=0.12, smooth=0.95, organic=0.0, bend=0.0, nucleus=0.0,
            maturity_thr=0.5, maturity_lo=0.0, mat_lambda=(4.0, 8.0), keep_margin=0.3, rho_min=0.05,
            shell_tris=40000, leaves=False, n_plates=0, max_tris=150000)

VARIANTS = {
    "T1-theater-mature": dict(chamber="theater", seed=11, maturity_thr=0.36, n_roots=14, n_attr=1600, infill=0.95, edge=0.45),
    "T2-mixed-half": dict(chamber="mixed", seed=22, maturity_thr=0.5, n_roots=12, n_attr=1300, infill=0.95, edge=0.45),
    "T3-cave-sparse": dict(chamber="cave", seed=33, maturity_thr=0.62, n_roots=9, n_attr=800, infill=0.8, loop=0.8, edge=0.55, rmax=0.13, r0=0.014),
    "T4-mixed-half-leaves": dict(chamber="mixed", seed=22, maturity_thr=0.5, n_roots=12, n_attr=1300, infill=0.95, edge=0.45, leaves=True, n_plates=1400),
}


def rand_field(seed, lam, n=6):
    r = np.random.default_rng(seed)
    K = []
    for _ in range(n):
        k = r.normal(size=3)
        k /= np.linalg.norm(k)
        K.append((k * 2 * np.pi / r.uniform(*lam), r.uniform(0, 2 * np.pi)))

    def f(p):
        s = sum(np.sin(p @ k + ph) for k, ph in K) / n
        return 0.5 + 0.5 * np.clip(s * 2.2, -1, 1)
    return f


def build(P, ch, log=print):
    t0 = time.time()
    rng = np.random.default_rng(P["seed"])
    up = np.array([0.0, np.cos(np.radians(P["tilt"])), np.sin(np.radians(P["tilt"]))])
    R = rot_axis(up, np.radians(P["azimuth"])) @ rot_from_to(qc.UNIT_PAR[0], up)
    center = np.array(P["center"], float)
    q = qc.generate(P["edge"], lambda p: np.linalg.norm(p, axis=1) < 10.5)
    pos = q["pos"] @ R.T + center
    n_all = len(pos)
    fv = ch.sample(pos)
    keep = keepout_hull(P["keep_margin"])
    inkeep = keep(pos)
    nrm_in = np.zeros_like(pos)  # gradient of f: points into the rock
    cand = (fv < -P["fmin"] * 0.5) & (fv > -(P["bmax"] + 0.3))
    ci = np.where(cand)[0]
    nrm_in[ci] = ch.grad(pos[ci])
    amask = ch.amp_mask(pos[:, 0], pos[:, 1], pos[:, 2])
    mat = rand_field(P["seed"] + 9, P["mat_lambda"])(pos)
    mfac = P["maturity_lo"] + (1 - P["maturity_lo"]) * smoothstep(P["maturity_thr"] - 0.12, P["maturity_thr"] + 0.12, mat)
    # surface role: ceiling (rock above), wall, floor (rock below)
    ny = nrm_in[:, 1]
    role_w = np.where(ny > 0.45, 1.0, np.where(ny < -0.6, 0.0, 0.9))
    zw = 0.05 + 0.95 * smoothstep(-3.2, 1.8, pos[:, 2])  # thinner toward the screen wall
    rho = smoothstep(0.1, 0.9, amask) * role_w * mfac * zw * smoothstep(0.35, 1.5, pos[:, 1])
    allowed = cand & (fv < -P["fmin"]) & (fv > -P["bmax"]) & ~inkeep & (amask > 0.12) & (role_w > 0) & (pos[:, 1] > 0.5)  # paths may cross bare regions; rho only steers attractors and infill
    E = q["edges"]; ED = q["edge_dir"]
    ok = allowed[E[:, 0]] & allowed[E[:, 1]]
    E, ED = E[ok], ED[ok]
    nE = len(E)
    wob = np.exp(P["wobble"] * rng.normal(size=nE))
    dirw = np.ones(6)
    dirw[int(np.argmax(np.abs((qc.UNIT_PAR @ R.T)[:, 1])))] = P["dir_vert"]
    depth = -0.5 * (fv[E[:, 0]] + fv[E[:, 1]]) - P["fmin"]
    ecost = P["edge"] * wob * dirw[ED] * (1 + P["depthk"] * np.clip(depth, 0, None) / P["bmax"])
    adj = [[] for _ in range(n_all)]
    for e, (a, b) in enumerate(E):
        adj[a].append((b, e)); adj[b].append((a, e))
    log(f"scaffold: {n_all} vertices, {int(cand.sum())} in the surface band, {int(allowed.sum())} allowed, {nE} edges ({time.time() - t0:.1f}s)")
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components
    ncomp, lab = connected_components(coo_matrix((np.ones(nE), (E[:, 0], E[:, 1])), shape=(n_all, n_all)), directed=False)
    ids = np.where(allowed)[0]
    csize = np.bincount(lab[ids], minlength=ncomp)
    cmass = np.bincount(lab[ids], weights=rho[ids], minlength=ncomp)
    good = [c for c in np.argsort(-cmass) if csize[c] >= 40 and cmass[c] > 0]
    inmain = np.isin(lab, good) & allowed
    log(f"  components with growth: {len(good)} of {ncomp} (sizes {[int(csize[c]) for c in good[:8]]})")
    # roots: ledge tops (rock surface facing up: gradient points down), spread out, shared among components by density mass
    ledge = inmain & (ny < -0.25) & (pos[:, 1] > 0.5) & (pos[:, 1] < 3.6) & (rho > 0.15)
    lid = np.where(ledge)[0]
    roots = []
    if len(lid):
        order = rng.permutation(lid)
        for v in order:
            if len(roots) >= P["n_roots"]:
                break
            if all(np.linalg.norm(pos[v] - pos[r]) > 1.6 for r in roots):
                roots.append(int(v))
    for c in good:  # every component that can grow gets at least one root (its lowest well-lit node)
        if any(lab[r] == c for r in roots):
            continue
        mem = np.where((lab == c) & allowed & (rho > 0.1))[0]
        if len(mem):
            roots.append(int(mem[np.argmin(pos[mem, 1])]))
    cn = np.where(inmain & (pos[:, 1] > 1.8) & (rho > P["rho_min"]))[0]
    if len(roots) == 0 or len(cn) == 0:
        raise SystemExit(f"no growth possible: {len(roots)} roots, {len(cn)} attractor candidates")
    prob = rho[cn] ** P["attr_pow"]; prob /= prob.sum()
    attr = rng.choice(cn, size=min(P["n_attr"], len(cn)), replace=False, p=prob)
    parent = {r: -1 for r in roots}
    rdist = {r: 0.0 for r in roots}
    tree_edge = {}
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
        for (child_side, new_side, e) in chain:
            parent[new_side] = child_side
            rdist[new_side] = rdist[child_side] + P["edge"]
            tree_edge[(min(child_side, new_side), max(child_side, new_side))] = e
        nattach += 1
    children = {}
    for c, p in parent.items():
        if p >= 0:
            children.setdefault(p, []).append(c)
    roots = [r for r in roots if r in children]
    log(f"growth: {len(roots)} live roots, {len(parent)} tree nodes, {nattach}/{len(attr)} attractors attached ({time.time() - t0:.1f}s)")
    # cellular automaton
    live = set(parent.keys())
    extra = {}
    cmask = inmain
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
            live.add(v); parent[v] = u; rdist[v] = rdist[u] + P["edge"]
            tree_edge[(min(u, v), max(u, v))] = e
        log(f"  CA gen {g}: {len(born)} born")
    for e in range(nE):
        a, b = int(E[e, 0]), int(E[e, 1])
        key = (min(a, b), max(a, b))
        if a in live and b in live and key not in tree_edge and key not in extra:
            if rng.random() < P["loop"] * (0.5 * (rho[a] + rho[b])):
                extra[key] = e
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
    # thickness: pipe model, then clearance cap
    kids = {}
    for c, p in parent.items():
        if p >= 0:
            kids.setdefault(p, []).append(c)
    order = sorted(parent.keys(), key=lambda n: -rdist[n])
    rad = {}
    m = P["murray"]
    for v in order:
        chn = kids.get(v)
        rad[v] = P["r0"] if not chn else max(P["r0"], min(P["rmax"], (sum(rad[c] ** m for c in chn)) ** (1 / m)))
    for v in rad:
        rad[v] = max(0.006, min(rad[v], -fv[v] - 0.015))
    # root stubs sunk into the rock
    stubs = []
    for r in roots:
        p0 = pos[r]
        p1 = p0 + nrm_in[r] * (-fv[r] + 0.25)
        stubs.append((p0, p1, rad[r], rad[r] * 0.55))
    return dict(P=P, pos=pos, parent=parent, kids=kids, rad=rad, tree_edge=tree_edge, extra=extra, E=E, ED=ED, R=R, center=center,
                roots=roots, rho=rho, keep=keep, adj=adj, qc=q, attr=attr, rng=rng, t0=t0, stubs=stubs, fv=fv, nrm_in=nrm_in, mat=mat)


def leaf_layer(G, ch, P):
    """Option: folded leaf cards at twig tips and along thin twigs, flat scale plates on the rock near the growth. Plain grey, double-sided."""
    rng = np.random.default_rng(P["seed"] + 31)
    pos, parent, kids, rad, nrm_in, fv = G["pos"], G["parent"], G["kids"], G["rad"], G["nrm_in"], G["fv"]
    V, N, I = [], [], []

    def add(poly_pts, nrm):
        base = sum(len(v) for v in V)
        pts = np.asarray(poly_pts)
        V.append(pts); N.append(np.tile(nrm, (len(pts), 1)))

    tris = []
    verts = []
    norms = []

    def push(tri_pts):
        i = len(verts)
        for p in tri_pts:
            verts.append(p)
        n = np.cross(tri_pts[1] - tri_pts[0], tri_pts[2] - tri_pts[0])
        n /= np.linalg.norm(n) + 1e-12
        norms.extend([n] * 3)
        tris.append((i, i + 1, i + 2))

    nleaf = 0
    for v, p in parent.items():
        thin = rad[v] < P["r0"] * 1.7
        tip = not kids.get(v)
        if not (tip or (thin and rng.random() < 0.25)):
            continue
        if p < 0:
            continue
        d = pos[v] - pos[p]
        d /= np.linalg.norm(d)
        if ch.amp_mask(*pos[v][:, None])[0] < 0.5:
            continue
        for _ in range(3 if tip else 1):
            # leaf frame: along a direction near d, tilted away from the rock
            away = -nrm_in[v]
            a = d + 0.6 * away + 0.5 * rng.normal(size=3)
            a /= np.linalg.norm(a)
            s = np.cross(a, rng.normal(size=3)); s /= np.linalg.norm(s)
            L = rng.uniform(0.14, 0.24); W = L * rng.uniform(0.38, 0.5)
            base = pos[v] + 0.01 * a
            tip_pt = base + a * L
            mid = base + a * L * 0.45
            fold = np.cross(a, s) * 0.012  # slight fold along the midrib
            pl, pr = mid + s * W / 2 + fold, mid - s * W / 2 + fold
            push([base, pl, mid + 0 * fold]); push([base, mid, pr])
            push([mid, pl, tip_pt]); push([mid, tip_pt, pr])
            nleaf += 1
    # scale plates on the rock near ribs
    nplate = 0
    live = np.array(sorted(parent.keys()))
    if P["n_plates"] > 0 and len(live):
        for _ in range(P["n_plates"]):
            v = int(live[rng.integers(len(live))])
            # a point on the rock surface within ~0.5 m of the node (the node's own foot plus tangential jitter)
            foot = pos[v] + nrm_in[v] * (-fv[v])
            nn = nrm_in[v]
            t1 = np.cross(nn, rng.normal(size=3)); t1 /= np.linalg.norm(t1)
            t2 = np.cross(nn, t1)
            c = foot + (t1 * rng.normal() + t2 * rng.normal()) * 0.22
            g = ch.grad(c[None])[0]
            fc = ch.sample(c[None])[0]
            c = c + g * (-fc)  # project onto the surface
            if abs(ch.sample(c[None])[0]) > 0.05 or ch.amp_mask(*c[:, None])[0] < 0.8:
                continue
            nrm = -g
            e1 = np.cross(nrm, rng.normal(size=3)); e1 /= np.linalg.norm(e1)
            e2 = np.cross(nrm, e1)
            r_ = rng.uniform(0.07, 0.14)
            ctr = c + nrm * 0.012
            ring = [ctr + r_ * (np.cos(a) * e1 + np.sin(a) * e2 * 0.8) for a in np.linspace(0, 2 * np.pi, 7)[:-1]]
            for i in range(6):
                push([ctr + nrm * 0.006, ring[i], ring[(i + 1) % 6]])
            nplate += 1
    verts = np.array(verts); norms = np.array(norms); tris = np.array(tris)
    return (verts, norms, tris), dict(leaves=nleaf, plates=nplate, triangles=int(len(tris)))


def verify(G, ch, pos_rib, P):
    out = {}
    nodes = sorted(G["parent"].keys())
    pn = G["pos"][nodes]
    out["rib_nodes"] = len(nodes)
    out["nodes_in_keepout_hull"] = int(G["keep"](pn).sum())
    f = ch.sample(pn)
    out["nodes_inside_rock(f>0)"] = int((f > 0).sum())
    out["rib_vertices_inside_rock(f>0.02)"] = int((ch.sample(pos_rib) > 0.02).sum()) if len(pos_rib) else 0
    out["node_clearance_to_rock_m(min,median,max)"] = tuple(round(float(x), 2) for x in (-f.max(), -np.median(f), -f.min()))
    rl = np.array([G["rad"][n] for n in nodes])
    out["radius_cm(min,max)"] = (round(float(rl.min() * 100), 2), round(float(rl.max() * 100), 2))
    out["roots"] = len(G["roots"])
    # sightline check: rib vertices that project inside the screen outline (grown 0.15 m) and lie nearer than the screen, from three eyes
    scr = np.array([[-SCREEN_W / 2 - 0.15, SCREEN_Y - SCREEN_H / 2 - 0.15], [SCREEN_W / 2 + 0.15, SCREEN_Y + SCREEN_H / 2 + 0.15]])
    cnt = {}
    for nm, eye in (("spawn", (0, 1.65, 0)), ("left_seat", (-2.5, 1.5, 4.5)), ("right_seat", (2.5, 1.5, 4.5)), ("back_centre", (0, 1.3, 5.5))):
        eye = np.array(eye, float)
        d = pos_rib - eye
        tt = (SCREEN_Z - eye[2]) / d[:, 2]
        ok = (tt > 0) & (tt < 1)
        hit = eye[None] + d * tt[:, None]
        inside = ok & (hit[:, 0] > scr[0, 0]) & (hit[:, 0] < scr[1, 0]) & (hit[:, 1] > scr[0, 1]) & (hit[:, 1] < scr[1, 1])
        cnt[nm] = int(inside.sum())
    out["rib_vertices_in_front_of_screen_outline(+0.15m)"] = cnt
    return out


def pick_cameras(G, ch, pos_rib):
    """A back-corner overview camera clear of rock and ribs, and the fixed section camera."""
    from scipy.spatial import cKDTree
    X, Y, Z = ch.ax
    tree = cKDTree(pos_rib)
    best = None
    for sx in (-1, 1):
        for gx in np.arange(1.0, 7.5, 0.25):
            for gz in np.arange(2.5, 6.6, 0.25):
                for gy in (1.7, 2.3):
                    p = np.array([sx * gx, gy, gz])
                    if ch.sample(p[None])[0] > -1.3:
                        continue
                    dmin = tree.query(p)[0]
                    if dmin < 1.0:
                        continue
                    # want: back and to the side, as far from the screen-side centreline as possible
                    score = abs(p[0]) * 0.8 + p[2] * 1.0 - 0.3 * abs(gy - 1.8)
                    if best is None or score > best[0]:
                        best = (score, p)
    cam = best[1] if best else np.array([-3.0, 1.7, 4.0])
    return dict(corner=dict(pos=[round(float(v), 2) for v in cam], look=[0.0, 1.5, -4.0], fov=75), spawn_eye=1.7)


def run(name, over, outdir, coarse=False, log=print):
    P = dict(BASE); P.update(over)
    t = time.time()
    C = dict(chm.CHAMBERS[P["chamber"]])
    h = 0.15 if coarse else chm.H_VOX
    ch = chm.Chamber(C, h)
    log(f"{name}: chamber '{P['chamber']}' field {ch.shape} at {h} m")
    ch.field(log)
    log(f"  field done ({time.time() - t:.1f}s)")
    v, F = ch.mesh(P["shell_tris"] if not coarse else 20000, log)
    parts_shell = chm.flat_split(v, F)
    G = build(P, ch, log)
    pos, nrm, idx, st, pn, nodes = sweep(G, P)
    lp = leafst = None
    if P["leaves"]:
        lp, leafst = leaf_layer(G, ch, P)
    V = verify(G, ch, np.vstack([pos, lp[0]]) if lp is not None else pos, P)
    cams = pick_cameras(G, ch, pos)
    parts = [("Floor", parts_shell["floor"], 0.50, False), ("Rock", parts_shell["rock"], 0.58, False), ("Ribs", (pos, nrm, idx), 0.55, False)]
    if P["leaves"]:
        parts.append(("Leaves", lp[:2] + (lp[2],), 0.50, True))
    g = Glb("worlds/grown-theater/grow2.py")
    g.no_marks = True
    g.build_chamber(parts, {"variant": name, "grown_theater_2": True})
    outp = Path(outdir) / f"{name}.glb"
    outp.parent.mkdir(parents=True, exist_ok=True)
    size = g.write(outp, f"grown-theater-2 {name}")
    tri = {"floor": int(len(parts_shell["floor"][2])), "rock": int(len(parts_shell["rock"][2])), "ribs": int(st["triangles"]), "leaves": int(leafst["triangles"]) if leafst else 0}
    tri["total"] = sum(tri.values())
    res = dict(variant=name, params={k: (list(v) if isinstance(v, tuple) else v) for k, v in P.items()}, chamber=C, triangles=tri, rib_mesh=st, leaf=leafst,
               checks=V, cameras=cams, glb_bytes=size, seconds=round(time.time() - t, 1), voxel=h)
    (Path(outdir) / f"{name}.json").write_text(json.dumps(res, indent=1, default=str))
    log(f"{name}: tris {tri}, glb {size / 1e6:.2f} MB, {res['seconds']}s")
    for k, val in V.items():
        log(f"    {k}: {val}")
    if tri["total"] > P["max_tris"]:
        log(f"    WARNING: over the {P['max_tris']} triangle budget")
    return res


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--variant"); ap.add_argument("--all", action="store_true"); ap.add_argument("--outdir", default="glb2")
    ap.add_argument("--coarse", action="store_true"); ap.add_argument("--set", action="append", default=[])
    a = ap.parse_args()
    over = {k: json.loads(v) for k, v in (s.split("=", 1) for s in a.set)}
    for n in (list(VARIANTS) if a.all else [a.variant]):
        o = dict(VARIANTS[n]); o.update(over)
        run(n, o, a.outdir, a.coarse)
