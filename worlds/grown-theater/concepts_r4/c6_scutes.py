"""c6 scutes: skin made of one shape that can never repeat. The Spectre (the 2023 aperiodic monotile) with S-curved sides, which turns it into the
jigsaw of a leaf's skin cells. Each flat rock face nucleates its own patch at a crevice and grows tile by tile (Eden growth, only where a whole
tile fits on the face): old tiles are thick and domed, the frontier is thin, small and pale."""
import heapq
import numpy as np
from scipy.spatial import cKDTree
from common import BED_N, plane_noise, screen_keepout, smoothstep, surface

EDGE = 0.050
R3 = np.sqrt(3) / 2
SP = np.array([(0, 0), (1, 0), (1.5, -R3), (1.5 + R3, 0.5 - R3), (1.5 + R3, 1.5 - R3), (2.5 + R3, 1.5 - R3), (3 + R3, 1.5), (3, 2), (3 - R3, 1.5), (2.5 - R3, 1.5 + R3),
               (1.5 - R3, 1.5 + R3), (0.5 - R3, 1.5 + R3), (-R3, 1.5), (0, 1)])
SUB = {"Gamma": ["Pi", "Delta", None, "Theta", "Sigma", "Xi", "Phi", "Gamma"], "Delta": ["Xi", "Delta", "Xi", "Phi", "Sigma", "Pi", "Phi", "Gamma"],
       "Theta": ["Psi", "Delta", "Pi", "Phi", "Sigma", "Pi", "Phi", "Gamma"], "Lambda": ["Psi", "Delta", "Xi", "Phi", "Sigma", "Pi", "Phi", "Gamma"],
       "Xi": ["Psi", "Delta", "Pi", "Phi", "Sigma", "Psi", "Phi", "Gamma"], "Pi": ["Psi", "Delta", "Xi", "Phi", "Sigma", "Psi", "Phi", "Gamma"],
       "Sigma": ["Xi", "Delta", "Xi", "Phi", "Sigma", "Pi", "Lambda", "Gamma"], "Phi": ["Psi", "Delta", "Psi", "Phi", "Sigma", "Pi", "Phi", "Gamma"],
       "Psi": ["Psi", "Delta", "Psi", "Phi", "Sigma", "Psi", "Phi", "Gamma"]}


def rot(deg):
    a = np.radians(deg); return np.array([[np.cos(a), -np.sin(a), 0], [np.sin(a), np.cos(a), 0], [0, 0, 1]])


def trans(p):
    t = np.eye(3); t[:2, 2] = p; return t


def ap(T, p):
    return T[:2, :2] @ p + T[:2, 2]


def spectre_tiles(levels):
    """Transforms (3x3) of every tile in the level-`levels` supertile."""
    quad = SP[[3, 5, 7, 11]]
    base = {k: [np.eye(3)] for k in SUB}
    base["Gamma"] = [np.eye(3), trans(SP[8]) @ rot(30)]
    for _ in range(levels):
        ts, tot, rm = [np.eye(3)], 0.0, np.eye(3); tq = quad.copy()
        for ang, fr, to in ((60, 3, 1), (0, 2, 0), (60, 3, 1), (60, 3, 1), (0, 2, 0), (60, 3, 1), (-120, 3, 3)):
            if ang:
                tot += ang; rm = rot(tot); tq = np.array([ap(rm, q) for q in quad])
            ts.append(trans(ap(ts[-1], quad[fr]) - tq[to]) @ rm)
        M = np.diag([-1.0, 1, 1]); ts = [M @ t for t in ts]
        sq = np.array([ap(ts[6], quad[2]), ap(ts[5], quad[1]), ap(ts[3], quad[2]), ap(ts[0], quad[1])])
        base = {k: [t @ x for t, s in zip(ts, sub) if s for x in base[s]] for k, sub in SUB.items()}
        quad = sq
    return np.array(base["Delta"])


def outline(sub=3, amp=0.17):
    """Every side is the same S-curve; it maps to itself under a half turn, so neighbours always fit."""
    pts = []
    for i in range(14):
        a, b = SP[i], SP[(i + 1) % 14]; t = np.arange(sub) / sub; d = b - a; nrm = np.array([-d[1], d[0]])
        pts.append(a + t[:, None] * d + (amp * np.sin(2 * np.pi * t))[:, None] * nrm)
    return np.concatenate(pts)


def facets(pos, idx, max_deg=13):
    """Near-planar faces of any mesh: region growing over welded triangles, compared with the running seed normal."""
    key = np.round(pos * 2000).astype(np.int64); _, w = np.unique(key, axis=0, return_inverse=True); f = w.reshape(-1)[idx]
    e1, e2 = pos[idx[:, 1]] - pos[idx[:, 0]], pos[idx[:, 2]] - pos[idx[:, 0]]
    cr = np.cross(e1, e2); ar = np.linalg.norm(cr, axis=1) / 2; n = cr / np.maximum(2 * ar[:, None], 1e-12)
    ed = np.sort(np.concatenate([f[:, [0, 1]], f[:, [1, 2]], f[:, [2, 0]]]), 1); t = np.tile(np.arange(len(f)), 3)
    o = np.lexsort((ed[:, 1], ed[:, 0])); ed, t = ed[o], t[o]; same = np.all(ed[1:] == ed[:-1], 1)
    adj = [[] for _ in range(len(f))]
    for a, b in zip(t[:-1][same], t[1:][same]):
        adj[a].append(b); adj[b].append(a)
    lab = np.full(len(f), -1); cs = np.cos(np.radians(max_deg)); out = []
    for s in np.argsort(-ar):
        if lab[s] >= 0: continue
        k = len(out); lab[s] = k; st = [s]; mem = [s]; m = n[s].copy()
        while st:
            q = st.pop()
            for r in adj[q]:
                if lab[r] < 0 and n[r] @ m > cs:
                    lab[r] = k; st.append(r); mem.append(r)
        out.append(np.array(mem))
    return [m for m in out if ar[m].sum() > 0.16], n, ar


def build(g, args):
    s = surface(g, 2048, args.cache)
    T = spectre_tiles(4)
    cen = SP.mean(0); tc = np.array([ap(t, cen) for t in T]); print("sheet tiles", len(T), "extent", np.ptp(tc, 0) * EDGE)
    out = outline(); no = len(out)
    chi = np.sign(np.linalg.det(T[0][:2, :2]))
    fc, tn, ar = facets(g.pos, g.idx)
    fc_n = [np.average(tn[m], 0, ar[m]) for m in fc]
    print("facets", len(fc))
    rng = np.random.default_rng(21); wanted = plane_noise(71, 9, 0.22, 0.6)
    V, NN, F, UV, C = [], [], [], [], []; base = 0; ntile = 0
    ptree = cKDTree(s["P"])
    for m, n in zip(fc, fc_n):
        n = n / np.linalg.norm(n); tri = g.pos[g.idx[m]]; c0 = np.average(tri.mean(1), 0, ar[m])
        if screen_keepout(c0[None])[0] < 0.9 or c0[1] < 0.2 or c0[2] < -4.0: continue
        g0 = wanted(c0[None])[0] + 0.45 * np.log(ar[m].sum() / 0.5)        # big faces first
        if g0 < 0.12: continue
        fill = rng.uniform(0.45, 0.95)
        u = np.cross(BED_N, n); u = u / np.linalg.norm(u) if np.linalg.norm(u) > 0.1 else np.cross([0, 0, 1.0], n) / np.linalg.norm(np.cross([0, 0, 1.0], n)); v = np.cross(n, u)
        # facet samples in its own plane
        k = np.maximum((ar[m] / 0.00018).astype(int), 1); r = np.repeat(np.arange(len(m)), k); b = rng.random((len(r), 2)); fl = b.sum(1) > 1; b[fl] = 1 - b[fl]
        X = tri[r, 0] + b[:, :1] * (tri[r, 1] - tri[r, 0]) + b[:, 1:] * (tri[r, 2] - tri[r, 0])
        uv = np.stack([(X - c0) @ u, (X - c0) @ v], 1); h = (X - c0) @ n; tr = cKDTree(uv)
        ang = np.radians(30 * rng.integers(0, 12)); Rm = np.array([[np.cos(ang), -np.sin(ang)], [np.sin(ang), np.cos(ang)]])
        shift = tc[rng.integers(0, len(tc))] if len(tc) < 3000 else tc[np.argsort(np.linalg.norm(tc - tc.mean(0), axis=1))[rng.integers(0, 1500)]]
        cand = np.nonzero(np.linalg.norm(tc - shift, axis=1) * EDGE < np.linalg.norm(uv, axis=1).max() + 0.1)[0]
        ok = {}
        for i in cand:
            p = ((out @ T[i][:2, :2].T + T[i][:2, 2]) - shift) @ Rm.T * EDGE
            d, j = tr.query(np.concatenate([p, p.mean(0)[None]]))
            if d.max() < 0.022 and np.ptp(h[j]) < 0.05:
                ok[i] = (p, h[j])
        if len(ok) < 4: continue
        ids = list(ok); pc = np.array([ok[i][0].mean(0) for i in ids]); nb = cKDTree(pc).query_ball_point(pc, 4.1 * EDGE)
        ao = s["ao"][ptree.query(c0 + pc[:, :1] * u + pc[:, 1:] * v)[1]]
        seeds = np.argsort(ao + rng.random(len(ids)) * 0.1)[: max(1, len(ids) // 60)]
        age = np.full(len(ids), -1); q = [(rng.random(), int(k)) for k in seeds]; heapq.heapify(q); step = 0; goal = max(3, int(fill * len(ids)))
        while q and step < goal:
            tt, k = heapq.heappop(q)
            if age[k] >= 0: continue
            age[k] = step; step += 1
            for j in nb[k]:
                if age[j] < 0: heapq.heappush(q, (tt + rng.exponential(1.0), j))
        for k in np.nonzero(age >= 0)[0]:
            p, hh = ok[ids[k]]; old = 1 - age[k] / max(step, 1)
            size = 0.66 + 0.31 * smoothstep(0.0, 0.35, old); rise = 0.003 + 0.013 * smoothstep(0, 0.8, old)
            c2 = p.mean(0); rings = ((size, -0.004), (size * 0.965, rise * 0.62), (size * 0.80, rise * 0.95)); X = []
            hc = hh[-1]
            for sc, z in rings:
                q2 = c2 + (p - c2) * sc; X.append(c0 + q2[:, :1] * u + q2[:, 1:] * v + ((hh[:-1] * sc + hc * (1 - sc)) + z)[:, None] * n)
            X.append((c0 + c2[0] * u + c2[1] * v + (hc + rise * 1.05) * n)[None])
            X = np.concatenate(X)
            out2 = (p - c2); od = out2[:, :1] * u + out2[:, 1:] * v; od /= np.linalg.norm(od, axis=1, keepdims=True)
            nr = np.concatenate([od, od * 0.75 + n * 0.65, od * 0.16 + n, n[None]]); nr /= np.linalg.norm(nr, axis=1, keepdims=True)
            i0 = np.arange(no); i1 = (i0 + 1) % no; ff = []
            for L in range(2):
                a, b2 = L * no, (L + 1) * no
                ff += [np.stack([a + i0, a + i1, b2 + i1], 1), np.stack([a + i0, b2 + i1, b2 + i0], 1)]
            ff.append(np.stack([2 * no + i0, 2 * no + i1, np.full(no, 3 * no)], 1)); ff = np.concatenate(ff)
            nf = np.cross(X[ff[0, 1]] - X[ff[0, 0]], X[ff[0, 2]] - X[ff[0, 0]])
            if np.sum(np.cross(X[ff[-1, 1]] - X[ff[-1, 0]], X[ff[-1, 2]] - X[ff[-1, 0]]) * n) < 0: ff = ff[:, ::-1]
            V.append(X); NN.append(nr); F.append(ff + base); base += len(X); ntile += 1
            edge = np.concatenate([np.zeros(no), np.full(no, 0.35), np.full(no, 0.7), [1.0]])
            UV.append(np.stack([edge, np.full(len(X), old)], 1))
            Tm = T[ids[k]]; oc = (np.degrees(np.arctan2(Tm[1, 0], Tm[0, 0])) / 30 % 12) / 12
            C.append(np.tile([oc, rng.random(), old, 1], (len(X), 1)))
    F = np.concatenate(F); print("scutes", ntile, "tris", len(F))
    g.add_mesh("Scutes", np.concatenate(V), np.concatenate(NN), F, uv=np.concatenate(UV), col=np.concatenate(C))
    return dict(use_lichen=False, c_glow=0.03)
