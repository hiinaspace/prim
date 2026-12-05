"""Grown theater iteration 8: glow as crystal seams, derived from the fracture geometry (no 3D noise anywhere in the mask).

Two kinds of emissive trace, both found on the rock surface from the joint-set planes the rock was cut with:

  arete  An edge of a block: the line where two joint planes (set k1 at bound i, set k2 at bound j) meet. The line is sampled every 1.5 cm,
         projected onto the final rock field, and kept where the surface really has an edge there: both planes' faces are found 5 cm to
         either side of the line (a face lies on plane 1 and another on plane 2, their normals differ by more than 30 degrees). A flat
         face that merely contains the line is rejected. The strip is a fold: its middle sits on the bevel, its two outer edges on the
         two faces, so it follows the rock without floating over the bevel.
  sheet  A thin planar sheet of crystal parallel to a joint set: the trace of a plane (one joint-set normal, an offset between two joint
         planes) on the rock surface, found as the zero contour of the field restricted to that plane inside a window of 0.7-1.6 m (a
         few blocks). On flat faces the trace is a straight line, on an edge it kinks. Windows are centred on random rock vertices.

Everything is straight segments (Ramer-Douglas-Peucker at 3 mm) with angular junctions. Candidates are built once with the 6-way
geometry; `select` keeps a random subset until the emissive area target is reached.
"""
import numpy as np
from scipy import ndimage
from skimage.measure import find_contours

import chamber as chm

TEX_M = 2.0  # metres of band per texture repeat (as grow5b)
LIFT = 0.004  # strips float this far over the field surface (the decimated mesh is within a few mm of it)
HW_ARETE = 0.026  # half-width on each face of an arete strip
HW_SHEET = 0.020


def sstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def fval(ch, p):
    return ndimage.map_coordinates(ch.f, ((np.asarray(p, float) - chm.GRID_LO) / ch.h).T, order=1, mode="nearest")


def grad(ch, p, e=0.012):
    p = np.asarray(p, float)
    g = np.empty_like(p)
    for i in range(3):
        d = np.zeros(3); d[i] = e
        g[:, i] = (fval(ch, p + d) - fval(ch, p - d)) / (2 * e)
    return g


def project(ch, p, iters=4):
    """Move points onto the f = 0 surface along the gradient. Returns points, unit normals (toward the cavity), residual f."""
    p = np.array(p, float)
    for _ in range(iters):
        f = fval(ch, p); g = grad(ch, p); n = np.linalg.norm(g, axis=1)
        p -= (f / np.clip(n, 0.3, 1.5))[:, None] * (g / np.maximum(n, 1e-9)[:, None])
    g = grad(ch, p); n = np.linalg.norm(g, axis=1)
    return p, -g / np.maximum(n, 1e-9)[:, None], fval(ch, p)


def rdp_idx(P, tol):
    n = len(P)
    keep = np.zeros(n, bool); keep[0] = keep[-1] = True
    stack = [(0, n - 1)]
    while stack:
        a, b = stack.pop()
        if b <= a + 1:
            continue
        d = P[b] - P[a]; L = np.linalg.norm(d)
        seg = P[a + 1:b] - P[a]
        dist = np.linalg.norm(seg, axis=1) if L < 1e-9 else np.linalg.norm(np.cross(seg, d / L), axis=1)
        k = int(dist.argmax())
        if dist[k] > tol:
            keep[a + 1 + k] = True
            stack.append((a, a + 1 + k)); stack.append((a + 1 + k, b))
    return np.nonzero(keep)[0]


def _arc(P):
    return np.concatenate([[0.0], np.cumsum(np.linalg.norm(np.diff(P, axis=0), axis=1))])


# ---- arete candidates ------------------------------------------------------------------------------------------------------------------
FACE_OFFSET = 0.03  # grow7's block field lowers every fracture face by 3 cm (best - 0.03): a face lies at its joint plane +-3 cm


def arete_chains(ch, log, step=0.015, near=0.025, mmax=0.03, min_len=0.25, probe=0.05, zmin=-1.6, ymin=0.3, min_dihedral_deg=30.0, tol=0.004):
    N = ch.N
    box_lo = chm.GRID_LO + 0.1; box_hi = chm.GRID_HI - 0.1
    box_lo = box_lo.copy(); box_lo[2] = zmin; box_lo[1] = ymin
    cos8 = np.cos(np.radians(8.0))
    out = []
    n_lines = n_samples = n_surf = n_faces = 0
    for k1, k2 in ((0, 1), (0, 2), (1, 2)):
        if abs(N[k1] @ N[k2]) > np.cos(np.radians(min_dihedral_deg)):
            continue
        d = np.cross(N[k1], N[k2]); d /= np.linalg.norm(d)
        Ainv = np.linalg.inv(np.stack([N[k1], N[k2], d]))
        s1 = np.cross(d, N[k1]); s1 /= np.linalg.norm(s1)
        s2 = np.cross(d, N[k2]); s2 /= np.linalg.norm(s2)
        for i, b1 in enumerate(ch.bounds[k1]):
            for j, b2 in enumerate(ch.bounds[k2]):
                for o1 in (-FACE_OFFSET, FACE_OFFSET):
                    for o2 in (-FACE_OFFSET, FACE_OFFSET):
                        c1, c2 = b1 + o1, b2 + o2  # the actual planes of the two faces
                        p0 = Ainv @ np.array([c1, c2, 0.0])
                        u0, u1 = -1e9, 1e9
                        for a in range(3):
                            if abs(d[a]) < 1e-9:
                                if not (box_lo[a] <= p0[a] <= box_hi[a]):
                                    u0, u1 = 1.0, 0.0
                                continue
                            ua, ub = (box_lo[a] - p0[a]) / d[a], (box_hi[a] - p0[a]) / d[a]
                            u0 = max(u0, min(ua, ub)); u1 = min(u1, max(ua, ub))
                        if u1 - u0 < min_len:
                            continue
                        n_lines += 1
                        u = np.arange(u0, u1, step)
                        p = p0 + u[:, None] * d
                        m = np.abs(fval(ch, p)) < near
                        if m.sum() * step < 0.7 * min_len:
                            continue
                        ids = np.nonzero(m)[0]
                        pl = p[ids]
                        n_samples += len(ids)
                        pp, nn, fr = project(ch, pl)
                        ok = (np.abs(fr) < tol) & (np.linalg.norm(pp - pl, axis=1) < mmax)
                        if not ok.any():
                            continue
                        n_surf += int(ok.sum())
                        ids, pl, pp, nn = ids[ok], pl[ok], pp[ok], nn[ok]
                        faces = {}
                        for tag, sdir, nk, ck in (("A", s1, N[k1], c1), ("B", s2, N[k2], c2)):
                            found = np.zeros(len(ids), bool)
                            sv = np.zeros((len(ids), 3)); nv = np.zeros((len(ids), 3))
                            for sg in (1.0, -1.0):
                                q, nq, fq = project(ch, pp + sg * probe * sdir, iters=3)
                                good = (np.abs(fq) < tol) & (np.abs(q @ nk - ck) < tol) & (np.abs(nq @ nk) > cos8) & ~found
                                sv[good] = sg * sdir; nv[good] = nq[good]; found |= good
                            faces[tag] = (found, sv, nv)
                        fa, sA, nA = faces["A"]; fb, sB, nB = faces["B"]
                        ok = fa & fb & ((nA * nB).sum(1) < np.cos(np.radians(min_dihedral_deg)))
                        if not ok.any():
                            continue
                        n_faces += int(ok.sum())
                        vi = ids[ok]
                        brk = np.nonzero(np.diff(vi) > 3)[0]
                        starts = np.concatenate([[0], brk + 1]); ends = np.concatenate([brk, [len(vi) - 1]])
                        sel_all = np.nonzero(ok)[0]
                        for a, b in zip(starts, ends):
                            if (vi[b] - vi[a]) * step < min_len:
                                continue
                            sl = sel_all[a:b + 1]
                            P_pp = pp[sl]
                            arc_full = (vi[a:b + 1] - vi[a]) * step
                            keep = set(rdp_idx(P_pp, 0.003).tolist())
                            L = arc_full[-1]
                            # taper ends and width variation need vertices: 5 cm from each end, and every 0.2 m
                            for tgt in np.concatenate([[0.05, L - 0.05], np.arange(0.2, L, 0.2)]):
                                keep.add(int(np.abs(arc_full - tgt).argmin()))
                            S = np.array(sorted(keep))
                            out.append(dict(kind=0, planes=(k1, k2, i, j), bounds=(float(c1), float(c2)), arc=arc_full[S], pl=pl[sl][S], pp=P_pp[S],
                                            nA=nA[sl][S], nB=nB[sl][S], sA=sA[sl][S], sB=sB[sl][S], length=float(L)))
    log(f"  arete candidates: {len(out)} chains, {sum(c['length'] for c in out):.1f} m ({n_lines} shifted lines tested, {n_samples} near-surface samples, "
        f"{n_surf} projected, {n_faces} with both faces)")
    return out


# ---- sheet candidates ------------------------------------------------------------------------------------------------------------------
def sheet_chains(ch, verts, vnrm, rng, log, n_target=180, win=(0.7, 1.6), res=0.01, zmin=-1.6, min_len=0.3, tol=0.003):
    N = ch.N
    cos25 = np.cos(np.radians(25.0)); cos20 = np.cos(np.radians(20.0))
    ok_v = np.nonzero((verts[:, 2] > zmin) & (verts[:, 1] > 0.5) & (verts[:, 1] < 5.5))[0]
    out = []
    tries = 0
    while len(out) < n_target and tries < n_target * 12:
        tries += 1
        vi = int(rng.choice(ok_v))
        c = verts[vi]
        k = int(rng.choice(3, p=[0.5, 0.3, 0.2]))
        nk = N[k]
        if abs(vnrm[vi] @ nk) > cos25:
            continue  # the face is nearly parallel to the plane: the trace would run along it
        level = float(nk @ c)
        bb = ch.bounds[k]
        if np.abs(bb - level).min() < 0.06:
            level += 0.09 * (1 if rng.random() < 0.5 else -1)
            if np.abs(bb - level).min() < 0.05:
                continue
        a = np.cross(nk, [0, 1, 0] if abs(nk[1]) < 0.9 else [1, 0, 0]); a /= np.linalg.norm(a)
        b = np.cross(nk, a)
        c0 = c + (level - nk @ c) * nk
        hu, hv = rng.uniform(*win), rng.uniform(*win)
        uu = np.arange(-hu, hu, res); vv = np.arange(-hv, hv, res)
        G = c0 + uu[:, None, None] * a + vv[None, :, None] * b
        F = fval(ch, G.reshape(-1, 3)).reshape(len(uu), len(vv))
        if F.min() > 0 or F.max() < 0:
            continue
        for cnt in find_contours(F, 0.0):
            if len(cnt) < 12:
                continue
            pts = c0 + (-hu + cnt[:, 0] * res)[:, None] * a + (-hv + cnt[:, 1] * res)[:, None] * b
            g = grad(ch, pts); nrm = -g / np.maximum(np.linalg.norm(g, axis=1), 1e-9)[:, None]
            good = (np.abs(nrm @ nk) < cos20) & (pts[:, 2] > zmin)
            idx = np.nonzero(good)[0]
            if len(idx) < 8:
                continue
            brk = np.nonzero(np.diff(idx) > 1)[0]
            for s, e in zip(np.concatenate([[0], brk + 1]), np.concatenate([brk, [len(idx) - 1]])):
                run = idx[s:e + 1]
                if len(run) < 8:
                    continue
                P = pts[run]
                S = rdp_idx(P, tol)
                Pq = P[S]
                arc = _arc(Pq)
                if arc[-1] < min_len:
                    continue
                out.append(dict(kind=1, planes=(k, -1, -1, -1), bounds=(level, 0.0), arc=arc, pp=Pq, length=float(arc[-1])))
    log(f"  sheet candidates: {len(out)} chains, {sum(c['length'] for c in out):.1f} m ({tries} windows tried)")
    return out


# ---- ribbons ---------------------------------------------------------------------------------------------------------------------------
def _width_var(arc, seed):
    r = np.random.default_rng(seed)
    ph = r.uniform(0, 2 * np.pi, 2); lam = r.uniform(0.35, 0.9, 2)
    return 0.80 + 0.20 * (np.sin(2 * np.pi * arc / lam[0] + ph[0]) + np.sin(2 * np.pi * arc / lam[1] + ph[1]))  # 0.4 .. 1.2


def build_candidate_strips(ch, chains, log):
    """Ribbons for every chain, projected onto the field surface. Returns the arrays and per-chain metadata (tri ranges, area)."""
    pos, nrm, uv, idx = [], [], [], []
    nv0 = 0
    meta = []
    for ci, c in enumerate(chains):
        rng_seed = 1000 + ci
        L = c["length"]; arc = c["arc"]
        ends = np.minimum(arc, L - arc)
        taper = 0.45 + 0.55 * sstep(0.0, 0.05, ends)
        uoff = float(np.random.default_rng(rng_seed + 7).random())
        P0, T0 = [], []
        if c["kind"] == 0:
            hw = HW_ARETE * _width_var(arc, rng_seed) * taper
            Lp = c["pl"] + hw[:, None] * c["sA"]; Rp = c["pl"] + hw[:, None] * c["sB"]
            Cp = c["pp"]
            Lq, nL, _ = project(ch, Lp, iters=3); Rq, nR, _ = project(ch, Rp, iters=3)
            nC = c["nA"] + c["nB"]; nC /= np.maximum(np.linalg.norm(nC, axis=1), 1e-9)[:, None]
            m = len(arc)
            verts = np.concatenate([Lq + LIFT * nL, Cp + LIFT * nC, Rq + LIFT * nR])  # blocks of m
            norms = np.concatenate([nL, nC, nR])
            u = arc / TEX_M + uoff
            uvs = np.concatenate([np.stack([u, np.zeros(m)], 1), np.stack([u, np.full(m, 0.5)], 1), np.stack([u, np.ones(m)], 1)])
            k = np.arange(m - 1)
            L_, C_, R_ = k, k + m, k + 2 * m
            tri = np.concatenate([np.stack([L_, C_, L_ + 1], 1), np.stack([C_, C_ + 1, L_ + 1], 1),
                                  np.stack([C_, R_, C_ + 1], 1), np.stack([R_, R_ + 1, C_ + 1], 1)])
        else:
            P = c["pp"]
            hw = HW_SHEET * _width_var(arc, rng_seed) * taper
            segs = len(P) - 1
            # subdivide long segments (width variation) to at most 0.25 m
            vv, nn, uu, ww = [], [], [], []
            tri_list = []
            for s in range(segs):
                a, b = P[s], P[s + 1]
                ns = max(1, int(np.ceil(np.linalg.norm(b - a) / 0.25)))
                ts = np.linspace(0, 1, ns + 1)
                pts = a + ts[:, None] * (b - a)
                w = hw[s] + ts * (hw[s + 1] - hw[s]); ar = arc[s] + ts * (arc[s + 1] - arc[s])
                mid = 0.5 * (pts[:-1] + pts[1:])
                mq, nq, _ = project(ch, mid, iters=3)
                tg = (b - a) / max(np.linalg.norm(b - a), 1e-9)
                for q in range(ns):
                    nrm_s = nq[q]
                    sd = np.cross(nrm_s, tg); sd /= max(np.linalg.norm(sd), 1e-9)
                    ends_p = np.stack([pts[q] - w[q] * sd, pts[q] + w[q] * sd, pts[q + 1] - w[q + 1] * sd, pts[q + 1] + w[q + 1] * sd])
                    eq, enq, _ = project(ch, ends_p, iters=3)
                    base = len(vv) * 1
                    vv.extend((eq + LIFT * enq).tolist()); nn.extend(enq.tolist())
                    uu.extend([[ar[q] / TEX_M + uoff, 0.0], [ar[q] / TEX_M + uoff, 1.0], [ar[q + 1] / TEX_M + uoff, 0.0], [ar[q + 1] / TEX_M + uoff, 1.0]])
                    tri_list.append([base, base + 1, base + 2]); tri_list.append([base + 1, base + 3, base + 2])
            verts = np.array(vv); norms = np.array(nn); uvs = np.array(uu); tri = np.array(tri_list)
        # winding: make the geometric normal agree with the surface normal
        tn = np.cross(verts[tri[:, 1]] - verts[tri[:, 0]], verts[tri[:, 2]] - verts[tri[:, 0]])
        flip = (tn * norms[tri[:, 0]]).sum(1) < 0
        tri = np.where(flip[:, None], tri[:, [0, 2, 1]], tri)
        area = float(0.5 * np.linalg.norm(np.cross(verts[tri[:, 1]] - verts[tri[:, 0]], verts[tri[:, 2]] - verts[tri[:, 0]]), axis=1).sum())
        pos.append(verts); nrm.append(norms); uv.append(uvs); idx.append(tri + nv0)
        meta.append(dict(kind=c["kind"], planes=list(c["planes"]), bounds=list(c["bounds"]), length=L, area=area, tri0=sum(len(t) for t in idx[:-1]),
                         tri1=sum(len(t) for t in idx), z=float(c["pp"][:, 2].mean())))
        nv0 += len(verts)
    S = dict(pos=np.vstack(pos).astype(np.float32), nrm=np.vstack(nrm).astype(np.float32), uv=np.vstack(uv).astype(np.float32), idx=np.vstack(idx).astype(np.uint32))
    log(f"  candidate strips: {len(chains)} chains, {sum(m['length'] for m in meta):.1f} m, {sum(m['area'] for m in meta):.2f} m2, {len(S['idx'])} tris")
    return S, meta


def pack_chains(chains, meta):
    """Centrelines for the machine check: concatenated points with offsets, plus the plane constants."""
    pts, off = [], [0]
    for c in chains:
        pts.append(c["pl"] if c["kind"] == 0 else c["pp"])
        off.append(off[-1] + len(pts[-1]))
    return dict(cl_pts=np.vstack(pts).astype(np.float64), cl_off=np.array(off), kind=np.array([m["kind"] for m in meta]),
                planes=np.array([m["planes"] for m in meta]), bounds=np.array([m["bounds"] for m in meta]), length=np.array([m["length"] for m in meta]),
                area=np.array([m["area"] for m in meta]), tri0=np.array([m["tri0"] for m in meta]), tri1=np.array([m["tri1"] for m in meta]),
                zmean=np.array([m["z"] for m in meta]))


def select(S, packed, area_target, sheet_frac, seed=5, min_len=0.3, N=None):
    """Random subset of chains: sheets up to `sheet_frac` of the area target, arete chains for the rest. Returns strips dict, chosen chain ids, stats."""
    r = np.random.default_rng(seed)
    kind, length, area = packed["kind"], packed["length"], packed["area"]
    # a chain whose ribbon strays off its fracture planes (a projection that jumped onto a neighbouring surface at a chip) is dropped
    ok = np.ones(len(kind), bool)
    if N is not None:
        for i in range(len(kind)):
            q = S["pos"][np.unique(S["idx"][packed["tri0"][i]:packed["tri1"][i]].reshape(-1))].astype(np.float64)
            k1, k2 = packed["planes"][i][0], packed["planes"][i][1]
            dev = np.abs(q @ N[k1] - packed["bounds"][i][0])
            if kind[i] == 0:
                dev = np.maximum(dev, np.abs(q @ N[k2] - packed["bounds"][i][1]))
                lim = 0.07
            else:
                lim = 0.035
            ok[i] = dev.max() <= lim
    chosen = []
    left = {}
    for kd, quota in ((1, sheet_frac * area_target), (0, (1 - sheet_frac) * area_target)):
        ids = np.nonzero((kind == kd) & (length >= min_len) & ok)[0]
        ids = ids[r.permutation(len(ids))]
        acc = 0.0
        left[kd] = ids[:0]
        for j, i in enumerate(ids):
            if acc >= quota:
                left[kd] = ids[j:]
                break
            chosen.append(int(i)); acc += area[i]
    # a kind that ran out of candidates hands its shortfall to the other kind
    total = float(area[chosen].sum())
    for kd in (1, 0):
        for i in left[kd]:
            if total >= area_target:
                break
            chosen.append(int(i)); total += area[i]
    chosen = sorted(chosen)
    keep_t = np.concatenate([np.arange(packed["tri0"][i], packed["tri1"][i]) for i in chosen])
    tris = S["idx"][keep_t]
    used, inv = np.unique(tris.reshape(-1), return_inverse=True)
    out = dict(pos=S["pos"][used], nrm=S["nrm"][used], uv=S["uv"][used], idx=inv.reshape(-1, 3).astype(np.uint32))
    tri_chain = np.concatenate([np.full(packed["tri1"][i] - packed["tri0"][i], i) for i in chosen])
    st = dict(chains=len(chosen), band_m=float(length[chosen].sum()), area_m2=float(area[chosen].sum()), tris=int(len(out["idx"])),
              sheet_chains=int((kind[chosen] == 1).sum()), arete_chains=int((kind[chosen] == 0).sum()),
              sheet_m=float(length[chosen][kind[chosen] == 1].sum()), arete_m=float(length[chosen][kind[chosen] == 0].sum()))
    return out, chosen, tri_chain, st
