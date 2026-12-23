"""Variety 4b: clusters of 3D fronds of mixed age growing out of crevices and ledges (pass 2 of v4).

Each frond is a space curve leaving the rock: a rachis that droops under gravity and ends in a curled crozier. Age sets the shape: age 0 is a
tight fiddlehead (spiral, no pinnae), mid ages are half unfurled (open lower part with pinnae, coiled tip), age 1 is open with a slight tip curl.
Pinnae are placed in opposite pairs along the open rachis (sine length profile, shrinking and folding up in the coil); each pinna is a curved
vein ribbon carrying pinnules. Fronds of age >= 0.72 are tripinnate: the pinnules are small axes with leaflet pairs of their own; younger
ones are bipinnate with lobed pinnules. Pinnules and leaflets are curved tapered ribbons with normals tilted across the width (smooth shading).
Glow is palette-driven (uv.x): leaf bodies dark (lit by the screen), a dim midrib, and tips brighter."""
import numpy as np
from vinelib import MeshBuf, norm, palette, sample_path_emitters
from common import smooth_noise

# u: 0..0.3 leaf body (no glow), 0.3..0.6 midribs (dim), 0.6..1 tips
PAL = palette([(0, (0.20, 0.28, 0.22)), (0.3, (0.22, 0.30, 0.26)), (0.5, (0.16, 0.24, 0.26)), (1, (0.18, 0.28, 0.32))],
              [(0, (0.004, 0.008, 0.012)), (0.3, (0.004, 0.008, 0.012)), (0.4, (0.004, 0.02, 0.05)), (0.55, (0.015, 0.07, 0.18)), (1, (0.15, 0.40, 0.8))])
RGB = (0.25, 0.55, 1.0)
G = np.array([0.0, -1.0, 0.0])


def rod(v, axis, ang):
    """Rodrigues rotation of v about unit axis by ang (scalars or broadcast)."""
    c, s = np.cos(ang), np.sin(ang)
    return v * c + np.cross(axis, v) * s + axis * np.dot(axis, v) * (1 - c)


def smoothstep(x):
    x = np.clip(x, 0, 1)
    return x * x * (3 - 2 * x)


def make_rachis(surf, p0, n0, rng, age, L, noise):
    """Space curve of one frond. Returns P (m,3), D (m,3) tangents, S (m,) arclength, s_open (arclength where the open part ends), B (curl axis)."""
    ds = 0.006
    m = int(L / ds) + 1
    # leave the rock: outward with an upward or lateral bias
    lat = norm(np.cross(n0, [0.0, 1.0, 0.0]) + 1e-6)
    up = norm(np.array([0.0, 1.0, 0.0]) - n0 * n0[1])
    d = norm(n0 * 0.75 + up * rng.uniform(0.15, 0.7) + lat * rng.uniform(-0.5, 0.5))
    if n0[1] < -0.5:  # on the ceiling: hang
        d = norm(n0 + lat * rng.uniform(-0.3, 0.3))
    # curl plane: contains d and a random mix of the wall normal and the lateral direction
    ref = norm(n0 * rng.uniform(0.3, 1.0) + lat * rng.uniform(-1, 1))
    b = norm(np.cross(d, ref))
    sgn = rng.choice([-1.0, 1.0])
    theta_tip = 2 * np.pi * 1.35 * (1 - age) + 1.25 * age
    Lc = L * (0.22 + 0.78 * (1 - age) ** 1.3)
    s_open = L - Lc
    k_open = (0.6 + 0.9 * age) / L
    a_c = max(theta_tip - k_open * Lc, 0.3) * 2.5 / Lc
    P = np.zeros((m, 3)); D = np.zeros((m, 3)); S = np.arange(m) * ds
    p = p0 + n0 * 0.002
    for i in range(m):
        P[i] = p; D[i] = d
        s = S[i]
        x = np.clip((s - s_open) / max(Lc, 1e-6), 0, 1)
        kc = a_c * x ** 1.5 if s > s_open else 0.0
        # droop toward gravity (open part), curl about b (coil part)
        ax = np.cross(d, G); an = np.linalg.norm(ax)
        if an > 1e-6:
            d = rod(d, ax / an, k_open * ds * min(1.0, an * 1.5) * (1.0 if s <= s_open else 0.4))
        if kc > 0:
            d = rod(d, b, sgn * kc * ds)
        # stay off the wall: if closer than 5 cm, bend outward
        q, nn = surf.project(p[None], k=4)
        sd = float(np.dot(p - q[0], nn[0]))
        if sd < 0.10:
            d = norm(d + nn[0] * (0.10 - sd) * 6 * ds * 12)
        d = norm(d)
        p = p + d * ds
    return P, D, S, s_open, b, sgn


def curve_batch(base, dirv, face, L, bend, nst, gdir=None):
    """M curves of nst stations: direction bends toward gdir (default gravity) at curvature `bend` (1/m). face (M,3) is the leaf face normal
    (orthogonalised each station). Returns P (M,nst,3), F (M,nst,3), SD (M,nst,3, the in-leaf side vector)."""
    M = len(base)
    g = np.broadcast_to(G if gdir is None else gdir, (M, 3))
    d = norm(dirv); f = norm(face)
    ds = (L / (nst - 1))[:, None]
    P = np.zeros((M, nst, 3)); F = np.zeros((M, nst, 3)); SD = np.zeros((M, nst, 3))
    p = base.copy()
    for j in range(nst):
        f = norm(f - d * np.sum(f * d, 1, keepdims=True))
        P[:, j] = p; F[:, j] = f; SD[:, j] = norm(np.cross(f, d))
        gp = g - d * np.sum(g * d, 1, keepdims=True)
        d = norm(d + gp * bend[:, None] * ds)
        p = p + d * ds
    return P, F, SD


def add_ribbons(mb, P, F, SD, W, prof, u0, u1, tilt=0.45, tip_point=True):
    """Curve stations -> tapered ribbons. W (M,) full width at prof==1; prof (nst,) width profile (last 0 when tip_point); u0,u1 (M,) glow coordinate
    from base to tip. Normals tilt +-tilt across the width so the flat strip shades as a gently folded leaf."""
    M, nst, _ = P.shape
    wv = (W[:, None] * np.asarray(prof)[None, :]) * 0.5       # (M,nst) half widths
    tt = np.linspace(0, 1, nst)[None, :]
    U = u0[:, None] + (u1 - u0)[:, None] * tt                  # (M,nst)
    nv = nst - 1 if tip_point else nst                         # stations with two verts; the tip is one vertex
    L_ = P[:, :nv] + SD[:, :nv] * wv[:, :nv, None]
    R_ = P[:, :nv] - SD[:, :nv] * wv[:, :nv, None]
    nl = norm(F[:, :nv] + SD[:, :nv] * tilt); nr = norm(F[:, :nv] - SD[:, :nv] * tilt)
    V = np.concatenate([L_, R_], 1)                            # (M, 2nv, 3): L stations then R stations
    Nn = np.concatenate([nl, nr], 1)
    Uv = np.concatenate([U[:, :nv], U[:, :nv]], 1)
    if tip_point:
        V = np.concatenate([V, P[:, -1:]], 1); Nn = np.concatenate([Nn, F[:, -1:]], 1); Uv = np.concatenate([Uv, U[:, -1:]], 1)
    nvt = V.shape[1]
    base = (np.arange(M) * nvt)[:, None]
    tris = []
    for j in range(nv - 1):
        a, b, c, d = j, j + 1, nv + j + 1, nv + j
        tris += [[a, b, c], [a, c, d]]
    if tip_point:
        tris += [[nv - 1, 2 * nv, 2 * nv - 1]]
    T = (np.array(tris)[None, :, :] + base[:, :, None]).reshape(-1, 3)
    uvs = np.stack([Uv.reshape(-1), np.full(Uv.size, 0.5)], 1)
    mb.add(V.reshape(-1, 3), norm(Nn.reshape(-1, 3)), uvs, T)


def pinna_set(rng, rP, rD, rS, s_open, L, b, sgn, age, tripinnate, surf, ds=0.006):
    """All pinnae of one frond as batches. Returns lists of arrays describing pinna veins (base, dir, face, length, bend, width, u0, u1) and
    the pinnule/leaflet specs derived later."""
    spacing = (0.10 if tripinnate else 0.085) * L
    s0 = 0.14 * L
    ss = np.arange(s0, L - 0.012, spacing)
    if len(ss) == 0:
        return None
    x_open = np.clip(ss / max(s_open, 1e-6), 0, 1)
    in_open = ss <= s_open
    Lp_max = 0.30 * L
    prof = np.where(in_open, np.sin(np.pi * (0.10 + 0.90 * x_open)) ** 0.7, 0.0)
    xc = np.clip((ss - s_open) / max(L - s_open, 1e-6), 0, 1)
    prof = np.where(in_open, prof, 0.34 * (1 - xc) ** 1.2)          # coil: shrinking
    Lp = Lp_max * prof * rng.uniform(0.9, 1.1, len(ss))
    keep = Lp > 0.012
    ss, Lp, in_open, xc = ss[keep], Lp[keep], in_open[keep], xc[keep]
    if len(ss) == 0:
        return None
    idx = np.clip(np.round(ss / ds).astype(int), 0, len(rP) - 1)
    pb, pd = rP[idx], rD[idx]
    # opposite pairs: side axis = curl axis b (perpendicular to the plane the rachis bends in)
    bb = np.broadcast_to(b, pb.shape)
    phi = np.deg2rad(np.where(in_open, 68.0, 30.0 + 20 * (1 - xc)))[:, None]
    out = []
    for sd in (1.0, -1.0):
        dirs = norm(pd * np.cos(phi) + sd * bb * np.sin(phi))
        face = norm(np.cross(dirs, pd) * sd + (-G) * 0.6)  # face looks up and outward
        out.append((pb.copy(), dirs, face, Lp.copy(), in_open.copy(), xc.copy()))
    return out


def build(surf, seed=51, n_fronds=36, region=None, seed_pts=None, focus_fn=None):
    """region: optional boolean mask over surf.pos allowed for frond bases. seed_pts: optional (n,3) preferred cluster centres."""
    rng = np.random.default_rng(seed)
    noise = smooth_noise(seed, kmin=6, kmax=16)
    ok = np.ones(len(surf.pos), bool) if region is None else region.copy()
    # crevices (low AO) or ledges (upward-facing), away from steep overhangs of the cave roof we still allow (they hang)
    crev = surf.ao < np.percentile(surf.ao[ok], 55)
    ledge = surf.nrm[:, 1] > 0.45
    cand = ok & (crev | ledge)
    cid = np.nonzero(cand)[0]
    # cluster centres
    n_cl = 9
    centres = []
    if seed_pts is not None:
        from scipy.spatial import cKDTree
        t = cKDTree(surf.pos[cid])
        _, j = t.query(seed_pts)
        pool = list(cid[np.unique(j)])
    else:
        pool = list(rng.permutation(cid))
    rng.shuffle(pool)
    for i in pool:
        if all(np.linalg.norm(surf.pos[i] - surf.pos[j]) > 0.8 for j in centres):
            centres.append(i)
            if len(centres) == n_cl:
                break
    sizes = np.array([9, 8, 7, 6, 5, 4, 3, 3, 2][: len(centres)]); sizes = np.round(sizes * n_fronds / max(sizes.sum(), 1)).astype(int)
    sizes = np.maximum(sizes, 1)
    from scipy.spatial import cKDTree
    tree = surf.tree
    bases = []
    ages = []
    for c, sz in zip(centres, sizes):
        rad = rng.uniform(0.10, 0.24) * (0.7 + 0.12 * sz)
        near = np.array(tree.query_ball_point(surf.pos[c], rad))
        near = near[cand[near]] if len(near) else near
        if len(near) < sz:
            near = np.array([c] * sz)
        pick = rng.choice(near, sz, replace=len(near) < sz)
        for p in pick:
            bases.append(p)
            ages.append(float(np.clip(rng.choice([rng.uniform(0.0, 0.3), rng.uniform(0.3, 0.72), rng.uniform(0.72, 1.0)], p=[0.22, 0.3, 0.48]), 0, 1)))
    mb = MeshBuf()
    emit = []
    allP = []
    stats_tris = {"rachis": 0}
    # accumulate batches over all fronds by type
    vein_b, vein_d, vein_f, vein_L, vein_u0 = [], [], [], [], []
    for bi, age in zip(bases, ages):
        p0, n0 = surf.pos[bi], surf.nrm[bi]
        L = (0.12 + 0.70 * age ** 0.8) * rng.uniform(0.85, 1.2)
        rP, rD, rS, s_open, b, sgn = make_rachis(surf, p0, n0, rng, age, L, noise)
        m = len(rP)
        allP.append(rP)
        face = np.broadcast_to(norm(-G * 0.5 + b * sgn), rP.shape)
        # rachis tube
        R = 0.0058 * L * (1 - 0.75 * np.linspace(0, 1, m)) * (0.6 + 0.4 * (1 - 0.5 * age)) + 0.0006
        if age < 0.2:
            R = R * 1.5
        u = 0.37 + 0.14 * np.linspace(0, 1, m) ** 1.5
        # tube centred on the curve: use path() with surface-like frame: N = a perpendicular vector
        Nv = norm(np.cross(rD, b))
        mb.path(rP, Nv, R, u, k=2, sink=0.0)
        emit += sample_path_emitters(rP, Nv, 0.15 + 0.7 * np.linspace(0, 1, m) ** 2, RGB, step=0.05, weight=0.7)
        if age < 0.12:
            continue
        trip = age >= 0.72
        ps = pinna_set(rng, rP, rD, rS, s_open, L, b, sgn, age, trip, surf)
        if ps is None:
            continue
        for (pb, dirs, face_, Lp, in_open, xc) in ps:
            vein_b.append(pb); vein_d.append(dirs); vein_f.append(face_); vein_L.append(np.stack([Lp, in_open.astype(float), xc, np.full(len(Lp), float(trip)), np.full(len(Lp), age)], 1))
    VB = np.concatenate(vein_b); VD = np.concatenate(vein_d); VF = np.concatenate(vein_f); VL = np.concatenate(vein_L)
    Lp, inop, xc, trip, agev = VL.T
    M = len(VB)
    # pinna veins: 5 stations, bend toward gravity and slightly forward, narrow ribbons
    nstp = 6
    bend = rng.uniform(0.3, 0.8, M) * (0.5 + 0.5 * agev) / Lp
    Pp, Fp, SDp = curve_batch(VB, VD, VF, Lp, bend, nstp)
    add_ribbons(mb, Pp, Fp, SDp, np.maximum(Lp * 0.012, 0.0012), np.array([1.0, 0.92, 0.82, 0.7, 0.55, 0.4]), np.full(M, 0.36), np.full(M, 0.40), tilt=0.2, tip_point=False)
    emit += [(Pp[i, -1] + Fp[i, -1] * 0.004, Fp[i, -1], np.asarray(RGB) * 0.35) for i in range(0, M, 4)]
    # pinnules at stations 1..4 of the pinna (both sides), length profile along the pinna
    stn = [1, 2, 3, 4, 5]
    lens = np.array([0.30, 0.32, 0.30, 0.26, 0.20])
    pn_b, pn_d, pn_f, pn_L, pn_W, pn_t = [], [], [], [], [], []
    for si, (j, fr) in enumerate(zip(stn, lens)):
        T = norm(Pp[:, j] - Pp[:, j - 1])
        for sdv in (1.0, -1.0):
            dirs = norm(T * np.cos(np.deg2rad(52)) + sdv * SDp[:, j] * np.sin(np.deg2rad(52)))
            face = norm(Fp[:, j] + 0.2 * (-G))
            pn_b.append(Pp[:, j]); pn_d.append(dirs); pn_f.append(face)
            pn_L.append(Lp * fr * rng.uniform(0.85, 1.1, M)); pn_t.append(trip)
    # tip pinnule
    Tt = norm(Pp[:, -1] - Pp[:, -2])
    pn_b.append(Pp[:, -1]); pn_d.append(Tt); pn_f.append(Fp[:, -1]); pn_L.append(Lp * 0.22); pn_t.append(trip)
    PB = np.concatenate(pn_b); PD = np.concatenate(pn_d); PF = np.concatenate(pn_f); PL = np.concatenate(pn_L); PT = np.concatenate(pn_t) > 0.5
    # bipinnate: lobed single leaf; tripinnate: slim axis plus leaflet pairs
    bi_ = ~PT
    bendl = rng.uniform(0.3, 0.8, len(PB)) / np.maximum(PL, 0.01)
    if bi_.any():
        P1, F1, S1 = curve_batch(PB[bi_], PD[bi_], PF[bi_], PL[bi_], bendl[bi_], 4)
        add_ribbons(mb, P1, F1, S1, PL[bi_] * 0.30, np.array([0.55, 1.0, 0.8, 0.0]), np.full(bi_.sum(), 0.08), np.full(bi_.sum(), 0.50), tilt=0.55)
        emit += [(P1[i, -1] + F1[i, -1] * 0.003, F1[i, -1], np.asarray(RGB) * 0.3) for i in range(0, bi_.sum(), 9)]
    if PT.any():
        tb, td, tf, tL = PB[PT], PD[PT], PF[PT], PL[PT]
        Pa, Fa, Sa = curve_batch(tb, td, tf, tL, bendl[PT], 3)
        add_ribbons(mb, Pa, Fa, Sa, np.maximum(tL * 0.02, 0.0010), np.array([1.0, 0.8, 0.5]), np.full(len(tb), 0.36), np.full(len(tb), 0.40), tilt=0.1, tip_point=False)
        # leaflets: pairs at 0.45 and 0.8 of the axis
        for j, fr in ((1, 0.5),):
            Tj = norm(Pa[:, j] - Pa[:, j - 1])
            for sdv in (1.0, -1.0):
                dl = norm(Tj * np.cos(np.deg2rad(55)) + sdv * Sa[:, j] * np.sin(np.deg2rad(55)))
                Pl, Fl, Sl = curve_batch(Pa[:, j], dl, Fa[:, j], tL * fr, 0.5 / np.maximum(tL, 0.01), 3)
                add_ribbons(mb, Pl, Fl, Sl, tL * fr * 0.34, np.array([0.7, 1.0, 0.0]), np.full(len(tb), 0.08), np.full(len(tb), 0.48), tilt=0.55)
        Pl, Fl, Sl = curve_batch(Pa[:, -1], norm(Pa[:, -1] - Pa[:, -2]), Fa[:, -1], tL * 0.35, 0.5 / np.maximum(tL, 0.01), 3)
        add_ribbons(mb, Pl, Fl, Sl, tL * 0.12, np.array([0.7, 1.0, 0.0]), np.full(len(tb), 0.08), np.full(len(tb), 0.52), tilt=0.55)
    pos, nrm, uv, idx = mb.cat()
    # keep leaves off the rock: push vertices that sank below 3 mm back out
    q, nn = surf.project(pos.astype(np.float64), k=4)
    sd = np.sum((pos - q) * nn, axis=1)
    push = np.clip(0.003 - sd, 0, 0.12)
    pos = (pos + nn * push[:, None]).astype(np.float32)
    ep = np.array([e[0] for e in emit]); en = np.array([e[1] for e in emit]); ec = np.array([e[2] for e in emit])
    ap = np.concatenate(allP)
    mids = [P[int(len(P) * 0.80)] for P, a in zip(allP, ages) if 0.3 < a < 0.85]
    part = dict(name="Vines_fronds", pos=pos, nrm=nrm, uv=uv, idx=idx, pal=PAL, emis_factor=(3.0, 3.0, 3.0), rough=0.55, double=True)
    return dict(part=part, emit=(ep, en, ec), pts=ap, centres=np.array(mids) if mids else surf.pos[np.array(centres)],
                stats=dict(fronds=len(bases), clusters=len(centres), ages=[round(a, 2) for a in ages], pinnae=int(M), tris=len(idx)))
