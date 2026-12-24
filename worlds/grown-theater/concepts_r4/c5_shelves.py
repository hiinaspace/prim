"""c5 shelves: a colony that feeds on the film. Every plate sits in a crevice that can see the screen, is as wide as the light it gets there (area-light
form factor, occlusion ray-cast against the rock), and leans a little toward it. Nobody placed them. The gills underneath give the light back."""
import numpy as np
import trimesh
from scipy.spatial import cKDTree
from common import SCREEN_C, SCREEN_H, SCREEN_W, plane_noise, screen_keepout, smoothstep, surface

NA, NR = 15, 4


def build(g, args):
    s = surface(g, 2048, args.cache)
    P, N, ao = s["P"], s["N"], s["ao"]
    rng = np.random.default_rng(8)
    lm = g.image(g.markup["lichen_mask"])[..., 0].astype(np.float32) / 255
    f = lm.shape[0] / 2048
    lv = lm[(s["y"] * f).astype(int), (s["x"] * f).astype(int)]
    c = np.nonzero((lv > 0.06) & (ao > 0.2) & (P[:, 1] > 0.35) & (P[:, 1] < 4.6) & (N[:, 1] > -0.75) & (screen_keepout(P) > 0.7))[0]
    c = rng.permutation(c)[:120000]
    mesh = trimesh.Trimesh(g.pos, g.idx, process=False)
    # light at each site: 6 rays to points on the screen
    E = np.zeros(len(c)); Ldir = np.zeros((len(c), 3))
    for sx in (-0.33, 0, 0.33):
        for sy in (-0.25, 0.25):
            t = SCREEN_C + np.array([sx * SCREEN_W, sy * SCREEN_H, 0.03]); o = P[c] + N[c] * 0.05
            v = t - o; r = np.linalg.norm(v, axis=1); v /= r[:, None]
            ti = mesh.ray.intersects_first(o, v); q0 = np.maximum(ti, 0)       # a hit counts only in front of the screen
            fn, a0 = mesh.face_normals[q0], mesh.triangles[q0, 0]
            th = np.sum((a0 - o) * fn, 1) / np.where(np.abs(np.sum(v * fn, 1)) < 1e-6, 1e-6, np.sum(v * fn, 1))
            hit = (ti >= 0) & (th < r - 0.05)
            ff = np.clip(-v[:, 2], 0, 1) / r ** 2 * (~hit)
            E += ff; Ldir += v * ff[:, None]
    Ldir /= np.linalg.norm(Ldir, axis=1, keepdims=True) + 1e-9
    lit = E > np.percentile(E[E > 0], 12)
    c, E, Ldir = c[lit], E[lit], Ldir[lit]
    q = np.clip((E / np.percentile(E, 92)) ** 0.55, 0.12, 1.15)
    col = plane_noise(66, 9, 0.35, 1.0)(P[c])
    ok = col > 0.0
    c, q, Ldir, col = c[ok], q[ok], Ldir[ok], col[ok]
    R = (0.035 + 0.15 * q) * np.exp(rng.normal(0, 0.38, len(c))) * smoothstep(-0.4, 0.8, col) ** 0.5
    order = np.argsort(-R * rng.uniform(0.6, 1.0, len(c)))
    acc = []; up0 = np.array([0, 1.0, 0])
    grid = {}
    for i in order:
        if R[i] < 0.028:
            continue
        k = tuple((P[c[i]] / 0.45).astype(int)); bad = False
        for dx in np.ndindex(3, 3, 3):
            for j in grid.get((k[0] + dx[0] - 1, k[1] + dx[1] - 1, k[2] + dx[2] - 1), ()):
                dd = P[c[i]] - P[c[j]]
                hv = dd - up0 * dd[1]                                    # tiers: close above each other, spread sideways
                if (hv @ hv) / (0.44 * (R[i] + R[j])) ** 2 + dd[1] ** 2 / (0.012 + 0.15 * (R[i] + R[j])) ** 2 < 1:
                    bad = True; break
            if bad: break
        if not bad:
            grid.setdefault(k, []).append(i); acc.append(i)
        if len(acc) >= 2600:
            break
    print("plates", len(acc))
    up = np.array([0, 1.0, 0])
    V, NN, F, UV, UV2, C = [], [], [], [], [], []
    base = 0
    for i in acc:
        p, n, L, r = P[c[i]], N[c[i]], Ldir[i], R[i]
        pn = 1.0 * up + 0.30 * L + rng.normal(0, 0.05, 3); pn /= np.linalg.norm(pn)       # the plate's upper face
        o = n - pn * (n @ pn)
        if np.linalg.norm(o) < 0.15:
            o = L - pn * (L @ pn)
        o /= np.linalg.norm(o) + 1e-9; t = np.cross(pn, o)
        a = np.linspace(-1.75, 1.75, NA); rr = np.linspace(0.0, 1.0, NR + 1) ** 0.85
        ph = rng.uniform(0, 6.28, 3)
        lobe = 1 + 0.10 * np.sin(3 * a + ph[0]) + 0.07 * np.sin(5 * a + ph[1])
        A, Q = np.meshgrid(a, rr, indexing="ij")
        rad = Q * lobe[:, None] * r
        cup = r * (0.10 * Q ** 2 + 0.05 * np.sin(4 * A + ph[2]) * Q ** 2 - 0.12 * Q ** 6)
        X = p - n * 0.012 + (np.cos(A) * rad)[..., None] * o + (np.sin(A) * rad)[..., None] * t + cup[..., None] * pn
        du = np.gradient(X, axis=0); dv = np.gradient(X, axis=1); nn = np.cross(dv, du); nn /= np.linalg.norm(nn, axis=-1, keepdims=True) + 1e-9
        nn[:, 0] = pn
        nn *= np.sign(np.sum(nn * pn, -1, keepdims=True) + 1e-9)
        idx = np.arange(NA * (NR + 1)).reshape(NA, NR + 1) + base
        q0, q1, q2, q3 = idx[:-1, :-1], idx[1:, :-1], idx[1:, 1:], idx[:-1, 1:]
        F.append(np.concatenate([np.stack([q0, q2, q1], -1).reshape(-1, 3), np.stack([q0, q3, q2], -1).reshape(-1, 3)]))
        V.append(X.reshape(-1, 3)); NN.append(nn.reshape(-1, 3)); UV.append(np.stack([A / 3.5 + 0.5, Q], -1).reshape(-1, 2)); UV2.append(np.stack([rad, np.full_like(rad, r)], -1).reshape(-1, 2))
        h = rng.random(); C.append(np.tile([h, q[i] / 1.15, rng.random(), 1], (X.shape[0] * X.shape[1], 1)))
        base += X.shape[0] * X.shape[1]
    F = np.concatenate(F)
    print("plate tris", len(F))
    g.add_mesh("Shelves", np.concatenate(V), np.concatenate(NN), F, uv=np.concatenate(UV), uv2=np.concatenate(UV2), col=np.concatenate(C))
    return dict(use_lichen=False, c_glow=0.10)
