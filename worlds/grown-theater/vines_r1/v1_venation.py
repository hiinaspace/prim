"""Variety 1: space-colonization venation (Runions et al. 2007) creeping over the rock from crevices.

Attractors are scattered on the surface around low-AO seeds (irregular, noise-modulated domains); nodes grow toward them in the tangent
plane and are snapped back onto the surface, so the network hugs and follows the relief. Radii by a pipe model (parent^3 = sum child^3),
tips end in 1 mm capillaries, tips carry small leaf buds and glow (growth fronts); trunks stay dark."""
import numpy as np
from scipy.spatial import cKDTree
from vinelib import MeshBuf, norm, palette, sample_path_emitters
from common import smooth_noise, pick_seeds, make_focus, pick_close

PAL = palette([(0, (0.035, 0.04, 0.03)), (0.45, (0.06, 0.08, 0.05)), (0.5, (0.07, 0.13, 0.08)), (1, (0.10, 0.22, 0.12))],
              [(0, (0, 0, 0)), (0.2, (0.004, 0.02, 0.012)), (0.45, (0.03, 0.2, 0.12)), (0.5, (0.01, 0.06, 0.04)), (1, (0.3, 1.0, 0.7))])
RGB = (0.25, 0.9, 0.65)


def grow(surf, rng, seeds, dom_r, spacing, step=0.013, di=0.085, dk_mul=2.3, noise=None, max_it=400):
    A = []
    for s in seeds:
        r = dom_r * rng.uniform(0.8, 1.15)
        ids = surf.tree.query_ball_point(surf.pos[s], r * 1.5)
        ids = np.array(ids)
        d = np.linalg.norm(surf.pos[ids] - surf.pos[s], axis=1)
        lim = r * (0.55 + 0.5 * np.clip(0.5 + 0.35 * noise(surf.pos[ids]), 0, 1.2))
        keep = ids[d < lim]
        p = (spacing / 0.012) ** -2 * (0.45 + 0.9 * (1 - surf.ao[keep]))
        keep = keep[rng.random(len(keep)) < p]
        A.append(keep)
    A = np.unique(np.concatenate(A))
    Ap = surf.pos[A].copy()
    alive = np.ones(len(Ap), bool)
    N = [surf.pos[s] for s in seeds]
    Nn = [surf.nrm[s] for s in seeds]
    par = [-1] * len(seeds)
    last_dir = [np.zeros(3)] * len(seeds)
    for it in range(max_it):
        if not alive.any():
            break
        nodes = np.array(N)
        tree = cKDTree(nodes)
        ai = np.nonzero(alive)[0]
        d, j = tree.query(Ap[ai], distance_upper_bound=di)
        ok = np.isfinite(d)
        if not ok.any():
            break
        ai, j, d = ai[ok], j[ok], d[ok]
        v = (Ap[ai] - nodes[j]) / np.maximum(d, 1e-6)[:, None]
        S = np.zeros((len(nodes), 3)); np.add.at(S, j, v)
        grow_ids = np.nonzero(np.linalg.norm(S, axis=1) > 1e-9)[0]
        newp = []
        for g in grow_ids:
            nrm = Nn[g]
            dv = norm(S[g]); dv = dv - nrm * np.dot(dv, nrm)
            ld = last_dir[g]
            dv = norm(dv + 0.35 * ld + 0.12 * rng.normal(size=3)) if np.linalg.norm(dv) > 1e-6 else ld
            dv = dv - nrm * np.dot(dv, nrm)
            if np.linalg.norm(dv) < 1e-6:
                continue
            dv = norm(dv)
            newp.append((g, nodes[g] + dv * step, dv))
        if not newp:
            break
        gp = np.array([x[1] for x in newp])
        q, qn = surf.project(gp)
        dn, _ = tree.query(q)
        stuck = dn < step * 0.45          # the snapped child lands on an existing node: unreachable attractors, drop them
        added = 0
        for (g, _, dv), pq, nq, st in zip(newp, q, qn, stuck):
            if st:
                dead = ai[j == g]
                alive[dead] = False
                continue
            N.append(pq); Nn.append(nq); par.append(g); last_dir.append(dv); added += 1
        if not added and not stuck.any():
            break
        nodes = np.array(N)
        tree = cKDTree(nodes)
        dd, _ = tree.query(Ap[alive], distance_upper_bound=step * dk_mul)
        kill = np.isfinite(dd)
        idx = np.nonzero(alive)[0]
        alive[idx[kill]] = False
    return np.array(N), np.array(Nn), np.array(par), len(A), int(alive.sum())


def build(surf, seed=11, n_seeds=6, dom_r=0.7, spacing=0.046, leaf_prob=0.5):
    rng = np.random.default_rng(seed)
    noise = smooth_noise(seed)
    # seeds: low-AO crevices on the wall / vault between 0.3 and 3.4 m, away from the cut edges
    c = surf.pos
    mask = (c[:, 1] > 0.3) & (c[:, 1] < 3.4) & (c[:, 2] > -2.0) & (c[:, 2] < 1.0) & (surf.nrm[:, 0] > 0.15)
    seeds = pick_seeds(surf, rng, n_seeds, 0.85, mask=mask)
    P, Nn, par, na, left = grow(surf, rng, seeds, dom_r, spacing, noise=noise)
    n = len(P)
    ch = [[] for _ in range(n)]
    for i, p in enumerate(par):
        if p >= 0:
            ch[p].append(i)
    # radii: pipe model, bottom-up (children have larger indices than parents)
    r3 = np.zeros(n)
    tip_r = 0.0022
    dist_tip = np.full(n, 1e9)
    for i in range(n - 1, -1, -1):
        if not ch[i]:
            r3[i] = tip_r ** 3
            dist_tip[i] = 0.0
        else:
            dist_tip[i] = min(dist_tip[c_] + np.linalg.norm(P[c_] - P[i]) for c_ in ch[i])
        if par[i] >= 0:
            r3[par[i]] += r3[i]
    R = np.minimum(np.cbrt(r3), 0.012)
    glow = np.clip(0.20 + 0.30 * np.exp(-dist_tip / 0.04), 0, 0.5)
    # paths: a branch continues through its thickest child; others start at the parent
    paths = []
    stack = [i for i in range(n) if par[i] < 0]
    starts = [(i, [i]) for i in stack]
    work = [[i] for i in stack]
    while work:
        p = work.pop()
        cur = p[-1]
        while ch[cur]:
            cs = sorted(ch[cur], key=lambda c_: -R[c_])
            for o in cs[1:]:
                work.append([cur, o])
            cur = cs[0]
            p.append(cur)
        paths.append(p)
    mb = MeshBuf()
    emit = []
    leaf_base, leaf_dir, leaf_n, leaf_u, leaf_len = [], [], [], [], []
    for p in paths:
        if len(p) < 2:
            continue
        idx = np.array(p)
        # drop every other node on long thin runs to save triangles (they are 9 mm apart)
        if len(idx) > 6 and R[idx].max() < 0.0022:
            keep = np.arange(len(idx)); keep = keep[(keep % 2 == 0) | (keep == len(idx) - 1)]
            idx = idx[keep]
        mb.path(P[idx], Nn[idx], R[idx], glow[idx], k=(1 if R[idx].max() < 0.0026 else (2 if R[idx].max() < 0.006 else 3)), sink=0.35)
        emit += sample_path_emitters(P[idx], Nn[idx], glow[idx], RGB, step=0.03)
        tip = idx[-1]
        if not ch[tip] and len(p) > 5 and rng.random() < 0.9:
            d = norm(P[tip] - P[idx[-2]])
            leaf_base.append(P[tip]); leaf_dir.append(d); leaf_n.append(Nn[tip]); leaf_u.append(1.0); leaf_len.append(rng.uniform(0.024, 0.038))
        # a few side leaves along thicker runs (alternate sides, phyllotaxis-ish spacing)
        if len(idx) > 8 and R[idx].mean() < 0.003:
            for q in range(2, len(idx) - 2, 2):
                if rng.random() < 0.75:
                    t = norm(P[idx[q + 1]] - P[idx[q - 1]])
                    side = norm(np.cross(Nn[idx[q]], t)) * (1 if (q // 2) % 2 else -1)
                    leaf_base.append(P[idx[q]]); leaf_dir.append(norm(t * 0.6 + side * 0.8)); leaf_n.append(Nn[idx[q]])
                    leaf_u.append(0.85); leaf_len.append(rng.uniform(0.016, 0.028))
    if leaf_base:
        L = np.array(leaf_len)
        mb.leaf(np.array(leaf_base), np.array(leaf_dir), np.array(leaf_n), L, L * 0.55, np.array(leaf_u))
        for b, nn_, u, l in zip(leaf_base, leaf_n, leaf_u, leaf_len):
            emit.append((b + nn_ * 0.003, nn_, np.asarray(RGB) * 0.9 * u))
    pos, nrm, uv, idx = mb.cat()
    ep = np.array([e[0] for e in emit]); en = np.array([e[1] for e in emit]); ec = np.array([e[2] for e in emit])
    thick = P[R > 0.002]
    focus = make_focus(P, Nn)
    tips = P[dist_tip < 0.03]
    pc = pick_close(surf, tips, rng) if len(tips) else None
    if pc is not None:
        p, cam, _pn = pc
        focus["close"] = {"pos": cam.tolist(), "look": p.tolist(), "fov": 70}
        focus["mid"] = {"pos": (p + norm(cam - p) * 1.6).tolist(), "look": p.tolist(), "fov": 70}
    part = dict(name="Vines_venation", pos=pos, nrm=nrm, uv=uv, idx=idx, pal=PAL, emis_factor=(1.6, 1.6, 1.6), rough=0.55)
    stats = dict(nodes=int(n), attractors=int(na), left=int(left), paths=len(paths), tris=len(idx), leaves=len(leaf_base),
                 total_len_m=float(np.sum(np.linalg.norm(P[par[par >= 0]] - P[par >= 0], axis=1))) if (par >= 0).any() else 0.0)
    return dict(part=part, emit=(ep, en, ec), focus=focus, stats=stats, seeds=surf.pos[seeds])
