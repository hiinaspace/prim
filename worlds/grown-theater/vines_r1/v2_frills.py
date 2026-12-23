"""Variety 2: differential-growth frills (lichen / Floraform-like rosettes) on ledges and faces of the rock.

A small closed loop of nodes on the surface grows by the usual differential-growth rules (edge springs, neighbour smoothing, short-range
repulsion, outward growth biased by a noise field, edge subdivision when stretched) and is snapped back onto the rock every step, so the
loop buckles into ruffled lobes that follow the relief. Snapshots of the loop at increasing node counts are drawn as nested ridges, higher
toward the centre (growth rings), and the signed in-plane curvature lifts lobes off the rock like frills. The newest ridge glows (growth front)."""
import numpy as np
from scipy.spatial import cKDTree
from vinelib import MeshBuf, norm, palette, sample_path_emitters
from common import smooth_noise, pick_seeds, make_focus, pick_close

PAL = palette([(0, (0.05, 0.045, 0.035)), (0.5, (0.16, 0.14, 0.10)), (1, (0.30, 0.24, 0.14))],
              [(0, (0, 0, 0)), (0.3, (0.01, 0.006, 0.002)), (0.7, (0.25, 0.10, 0.02)), (1, (1.0, 0.5, 0.1))])
RGB = (1.0, 0.5, 0.1)


def grow_loop(surf, rng, center, normal, noise, n0=16, r0=0.012, l0=0.0055, snaps=(90, 190, 380, 700), max_it=9000):
    e1 = norm(np.cross(normal, [0.0, 1.0, 0.0] if abs(normal[1]) < 0.9 else [1.0, 0.0, 0.0]))
    e2 = np.cross(normal, e1)
    a = np.linspace(0, 2 * np.pi, n0, endpoint=False) + rng.normal(0, 0.05, n0)
    P = center + r0 * (np.cos(a)[:, None] * e1 + np.sin(a)[:, None] * e2)
    P, Nn = surf.project(P)
    out = []
    want = list(snaps)
    for it in range(max_it):
        n = len(P)
        prv, nxt = np.roll(P, 1, 0), np.roll(P, -1, 0)
        f = np.zeros_like(P)
        for q in (prv, nxt):
            d = q - P
            L = np.linalg.norm(d, axis=1, keepdims=True)
            f += 0.45 * d * (1 - l0 / np.maximum(L, 1e-9))
        f += 0.025 * ((prv + nxt) / 2 - P)
        tree = cKDTree(P)
        pairs = tree.query_pairs(l0 * 4.2, output_type="ndarray")
        if len(pairs):
            i, j = pairs[:, 0], pairs[:, 1]
            sep = np.minimum((i - j) % n, (j - i) % n)
            m = sep > 2
            i, j = i[m], j[m]
            d = P[i] - P[j]
            L = np.linalg.norm(d, axis=1, keepdims=True)
            push = 0.30 * l0 * d / np.maximum(L, 1e-9) * (l0 * 4.2 - L) / (l0 * 4.2)
            np.add.at(f, i, push); np.add.at(f, j, -push)
        t = nxt - prv
        outward = norm(np.cross(t, Nn))
        grow = 0.5 + 0.9 * np.clip(0.5 + 0.35 * noise(P), 0, 1.3)
        f += 0.0005 * outward * grow[:, None]
        f -= Nn * np.sum(f * Nn, axis=1, keepdims=True)
        fl = np.linalg.norm(f, axis=1, keepdims=True)
        f = f * np.minimum(1.0, 0.35 * l0 / np.maximum(fl, 1e-12))
        P = P + f
        P, Nn = surf.project(P)
        # grow: insert a node into a random edge (more where the growth field is high); the springs and repulsion make the loop buckle
        L = np.linalg.norm(np.roll(P, -1, 0) - P, axis=1)
        sub = (L > l0 * 0.55) & (rng.random(n) < 0.0030 * grow)
        if sub.any():
            mid = (P + np.roll(P, -1, 0)) / 2
            mid, midn = surf.project(mid)
            newP, newN = [], []
            for k in range(n):
                newP.append(P[k]); newN.append(Nn[k])
                if sub[k]:
                    newP.append(mid[k]); newN.append(midn[k])
            P, Nn = np.array(newP), np.array(newN)
        if want and len(P) >= want[0]:
            out.append((P.copy(), Nn.copy()))
            want.pop(0)
            if not want:
                break
    return out


def build(surf, seed=21, n_rosettes=7):
    rng = np.random.default_rng(seed)
    noise = smooth_noise(seed, kmin=14, kmax=30)
    noise2 = smooth_noise(seed + 5, kmin=60, kmax=110)
    bud_b, bud_d, bud_n = [], [], []
    c = surf.pos
    # faces that look into the room, mid-height, not in a crevice
    mask = (surf.nrm[:, 0] > 0.35) & (c[:, 1] > 0.5) & (c[:, 1] < 3.3) & (c[:, 2] > -1.9) & (c[:, 2] < 0.9) & (surf.ao > 0.55)
    seeds = pick_seeds(surf, rng, n_rosettes, 0.8, mask=mask, prefer_low_ao=False)
    mb = MeshBuf()
    emit = []
    allp, alln = [], []
    nsnap = 0
    for s in seeds:
        snaps = grow_loop(surf, rng, surf.pos[s], surf.nrm[s], noise)
        S = len(snaps)
        for si, (P, Nn) in enumerate(snaps):
            n = len(P)
            prv, nxt = np.roll(P, 1, 0), np.roll(P, -1, 0)
            t1, t2 = P - prv, nxt - P
            kap = np.sum(np.cross(t1, t2) * Nn, axis=1) / np.maximum(np.linalg.norm(t1, axis=1) * np.linalg.norm(t2, axis=1) * 0.0055, 1e-9)
            S1 = max(S - 1, 1)
            last = si == S - 1
            outv = norm(np.cross(t2 + t1, Nn))
            h = (0.013 + 0.007 * (S - 1 - si)) * (0.5 + 0.5 * np.clip(0.5 + 0.5 * noise(P * 1.7), 0, 1)) * (0.65 + 0.35 * np.clip(0.5 + 0.5 * noise2(P), 0, 1)) * (0.8 + 0.2 * np.tanh(2.0 * kap))
            base = P + Nn * 0.001
            top = P + Nn * h[:, None] + outv * (0.8 * h)[:, None]
            ut = (0.95 if last else 0.22 + 0.18 * si / S1) * (0.85 + 0.15 * np.clip(0.5 + 0.5 * noise(P), 0, 1)) * np.ones(n)
            ub = np.full(n, 0.04)
            V = np.concatenate([base, top])
            Nf = np.concatenate([outv, norm(outv * 0.6 + Nn * 0.8)])
            UVf = np.concatenate([np.stack([ub, np.full(n, 0.5)], 1), np.stack([ut, np.full(n, 0.5)], 1)])
            j = np.arange(n); j2 = (j + 1) % n
            I = np.concatenate([np.stack([j, j2, n + j2], 1), np.stack([j, n + j2, n + j], 1)])
            mb.add(V, Nf, UVf, I)
            if last:
                for q in range(0, n, 3):
                    bud_b.append(top[q]); bud_d.append(norm(outv[q] * 0.5 + Nn[q])); bud_n.append(Nn[q])
            loop = np.concatenate([np.arange(n), [0]])
            e_pts = top[loop]
            emit += sample_path_emitters(e_pts, Nn[loop], ut[loop] if last else ut[loop] * 0.35, RGB, step=0.03)
            allp.append(P); alln.append(Nn)
            nsnap += n
    if bud_b:
        Lb = np.full(len(bud_b), 0.0075)
        mb.leaf(np.array(bud_b), np.array(bud_d), np.array(bud_n), Lb, Lb * 0.6, np.full(len(bud_b), 1.0), lift=0.0)
    pos, nrm, uv, idx = mb.cat()
    ap = np.concatenate(allp); an = np.concatenate(alln)
    focus = make_focus(ap, an)
    # close view: a point on the biggest rosettes' rim with a clear 0.5 m line of sight
    cands = np.concatenate([allp[i] for i in np.argsort([-len(p) for p in allp])[:8]])
    pc = pick_close(surf, cands, rng)
    if pc is not None:
        p, cam, _pn = pc
        focus["close"] = {"pos": cam.tolist(), "look": p.tolist(), "fov": 70}
        focus["mid"] = {"pos": (p + norm(cam - p) * 1.6).tolist(), "look": p.tolist(), "fov": 70}
    ep = np.array([e[0] for e in emit]); en = np.array([e[1] for e in emit]); ec = np.array([e[2] for e in emit])
    part = dict(name="Vines_frills", pos=pos, nrm=nrm, uv=uv, idx=idx, pal=PAL, emis_factor=(1.6, 1.6, 1.6), rough=0.6)
    return dict(part=part, emit=(ep, en, ec), focus=focus, stats=dict(rosettes=len(seeds), loop_nodes=int(nsnap), tris=len(idx)), seeds=surf.pos[seeds])
