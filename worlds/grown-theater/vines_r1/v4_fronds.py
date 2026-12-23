"""Variety 4: recursive pinnate fronds with fiddlehead tips (L-system style, golden-angle / alternate phyllotaxis).

A rachis marches over the rock from a crevice (tangent-plane heading with meander, snapped to the surface every step) and ends in a
logarithmic-spiral crozier. Pinnae leave it alternately on both sides, angled toward the tip, their length following a sine profile along
the rachis; each pinna carries pinnules (leaf cards) the same way, at 1/3 scale: three orders of the same rule. Everything hugs the rock.
Glow: rachis dim, pinna tips and pinnules brighter, the crozier brightest."""
import numpy as np
from vinelib import MeshBuf, norm, palette, sample_path_emitters
from common import smooth_noise, pick_seeds, make_focus, pick_close

PAL = palette([(0, (0.03, 0.035, 0.04)), (0.45, (0.05, 0.07, 0.09)), (0.5, (0.06, 0.10, 0.14)), (1, (0.12, 0.20, 0.28))],
              [(0, (0, 0, 0)), (0.2, (0.004, 0.012, 0.03)), (0.45, (0.03, 0.12, 0.3)), (0.5, (0.01, 0.04, 0.1)), (1, (0.25, 0.6, 1.0))])
RGB = (0.25, 0.55, 1.0)


def tangent_rot(v, n, ang):
    """Rotate v about normal n by ang (radians)."""
    return v * np.cos(ang) + np.cross(n, v) * np.sin(ang) + n * np.dot(n, v) * (1 - np.cos(ang))


def march(surf, p0, d0, steps, step, rng, noise, turn=0.0, curl_from=None, curl_rate=0.0):
    P, Nn = [], []
    p, d = p0.copy(), d0.copy()
    q, n = surf.project(p[None]); p, n = q[0], n[0]
    for i in range(steps):
        P.append(p); Nn.append(n)
        wob = 0.35 * noise(p[None])[0]
        ang = turn * step * 6 + wob * 0.18
        if curl_from is not None and i >= curl_from:
            k = (i - curl_from)
            ang += curl_rate * (1.0 + 0.12 * k)
        d = tangent_rot(d, n, ang)
        d = norm(d - n * np.dot(d, n))
        p2 = p + d * step
        q, nn = surf.project(p2[None]); p, n = q[0], nn[0]
        d = norm(d - n * np.dot(d, n))
    return np.array(P), np.array(Nn)


def build(surf, seed=41, n_fronds=10):
    rng = np.random.default_rng(seed)
    noise = smooth_noise(seed, kmin=6, kmax=16)
    c = surf.pos
    mask = (surf.nrm[:, 0] > 0.25) & (c[:, 1] > 0.4) & (c[:, 1] < 3.2) & (c[:, 2] > -2.0) & (c[:, 2] < 1.0)
    seeds = pick_seeds(surf, rng, n_fronds, 0.8, mask=mask, prefer_low_ao=True)
    mb = MeshBuf()
    emit = []
    lf_b, lf_d, lf_n, lf_l, lf_u = [], [], [], [], []
    allp, alln = [], []
    n_pinna = 0
    for s in seeds:
        p0, n0 = surf.pos[s], surf.nrm[s]
        up = norm(np.array([0.0, 1.0, 0.0]) - n0 * n0[1])
        d0 = tangent_rot(up, n0, rng.uniform(-1.0, 1.0))
        step = 0.013
        nst = int(rng.uniform(34, 50))
        side = rng.choice([-1, 1])
        curl_from = int(nst * 0.72)
        P, Nn = march(surf, p0, d0, nst + 22, step, rng, noise, turn=0.0, curl_from=curl_from, curl_rate=side * 0.09)
        m = len(P)
        sfrac = np.minimum(np.arange(m) / curl_from, 1.0)
        R = 0.0055 * (1 - 0.8 * np.arange(m) / m) + 0.0007
        glow = 0.10 + 0.8 * np.clip((np.arange(m) - curl_from) / 22.0, 0, 1)
        mb.path(P, Nn, R, glow, k=2, sink=0.3)
        emit += sample_path_emitters(P, Nn, glow, RGB, step=0.03)
        allp.append(P); alln.append(Nn)
        T = np.gradient(P, axis=0); T = norm(T)
        # pinnae: alternate sides, 1.15 cm apart along the straight part of the rachis
        k = 0
        for i in range(2, curl_from, 1):
            if i % 1 != 0:
                continue
            sd = 1 if k % 2 == 0 else -1
            k += 1
            sf = i / curl_from
            Lp = 0.115 * np.sin(np.pi * (0.06 + 0.94 * sf)) ** 0.75 * rng.uniform(0.85, 1.15) + 0.01
            ang = sd * np.deg2rad(rng.uniform(48, 62))
            dp = tangent_rot(T[i], Nn[i], ang)
            pp, pn = march(surf, P[i], dp, 7, Lp / 7.0, rng, noise, turn=-sd * 0.8 * 0.0, curl_from=3, curl_rate=-sd * 0.12)
            if len(pp) < 3:
                continue
            Rp = np.linspace(0.0011, 0.0006, len(pp))
            gp = np.linspace(0.12, 0.45, len(pp))
            mb.path(pp, pn, Rp, gp, k=1, sink=0.3)
            n_pinna += 1
            Tp = norm(np.gradient(pp, axis=0))
            # pinnules (second order): alternate, angled to the tip, shrinking toward the pinna tip
            for j, fr in enumerate((0.3, 0.55, 0.8, 1.0)):
                jj = min(int(fr * (len(pp) - 1)), len(pp) - 1)
                for sdd in ((1, -1) if fr < 0.99 else (1,)):
                    dl = tangent_rot(Tp[jj], pn[jj], sdd * np.deg2rad(50) if fr < 0.99 else 0.0)
                    L_ = Lp * (0.30 - 0.05 * j) * rng.uniform(0.85, 1.1)
                    lf_b.append(pp[jj]); lf_d.append(dl); lf_n.append(pn[jj]); lf_l.append(L_); lf_u.append(0.7 + 0.3 * sf)
            emit.append((pp[-1] + pn[-1] * 0.004, pn[-1], np.asarray(RGB) * 0.5))
    L = np.array(lf_l)
    mb.leaf(np.array(lf_b), np.array(lf_d), np.array(lf_n), L, L * 0.42, np.array(lf_u), lift=0.0025)
    for b, nn_, u in zip(lf_b[::3], lf_n[::3], lf_u[::3]):
        emit.append((b + nn_ * 0.004, nn_, np.asarray(RGB) * 0.55 * u))
    pos, nrm, uv, idx = mb.cat()
    ep = np.array([e[0] for e in emit]); en = np.array([e[1] for e in emit]); ec = np.array([e[2] for e in emit])
    ap = np.concatenate(allp); an = np.concatenate(alln)
    focus = make_focus(ap, an)
    cands = np.concatenate([p[len(p) // 2:] for p in allp])
    pc = pick_close(surf, cands, rng)
    if pc is not None:
        p, cam, _pn = pc
        focus["close"] = {"pos": cam.tolist(), "look": p.tolist(), "fov": 70}
        focus["mid"] = {"pos": (p + norm(cam - p) * 1.6).tolist(), "look": p.tolist(), "fov": 70}
    part = dict(name="Vines_fronds", pos=pos, nrm=nrm, uv=uv, idx=idx, pal=PAL, emis_factor=(1.6, 1.6, 1.6), rough=0.5)
    return dict(part=part, emit=(ep, en, ec), focus=focus, stats=dict(fronds=len(seeds), pinnae=n_pinna, pinnules=len(lf_b), tris=len(idx)), seeds=surf.pos[seeds])
