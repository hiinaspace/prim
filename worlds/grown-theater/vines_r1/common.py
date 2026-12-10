import numpy as np
from vinelib import norm


def smooth_noise(seed, n=7, kmin=3.0, kmax=11.0):
    """Cheap smooth scalar field in 3D: sum of random plane waves, roughly zero mean, unit-ish range. Returns f(p (m,3)) -> (m,)."""
    rng = np.random.default_rng(seed)
    d = norm(rng.normal(size=(n, 3)))
    k = rng.uniform(kmin, kmax, n)[:, None] * d
    ph = rng.uniform(0, 2 * np.pi, n)
    return lambda p: np.sin(np.asarray(p) @ k.T + ph).sum(1) / np.sqrt(n / 2.0)


def pick_seeds(surf, rng, n, min_dist, mask=None, prefer_low_ao=True):
    """Spread seed points on the surface (low AO preferred: crevices), at least min_dist apart."""
    ok = np.ones(len(surf.pos), bool) if mask is None else mask.copy()
    if prefer_low_ao:
        ok &= surf.ao < np.percentile(surf.ao[ok], 35)
    ids = np.nonzero(ok)[0]
    rng.shuffle(ids)
    out = []
    for i in ids:
        if all(np.linalg.norm(surf.pos[i] - surf.pos[j]) > min_dist for j in out):
            out.append(i)
            if len(out) == n:
                break
    return np.array(out)


def make_focus(points, normals):
    """Two fixed views for a variety: room scale (about 4 m from the wall, looking along the wall's mean normal's inverse) and close (0.5 m)."""
    c = points.mean(0)
    nrm = normals.mean(0); nrm /= np.linalg.norm(nrm)
    # close: nearest dense spot
    d = np.linalg.norm(points - c, axis=1)
    i = int(np.argmin(d))
    fp, fn = points[i], normals[i]
    horiz = np.array([nrm[0], 0, nrm[2]]); horiz /= max(np.linalg.norm(horiz), 1e-6)
    room_pos = np.array([c[0] + 4.0 * (1 if horiz[0] > 0 else -1) * abs(horiz[0]) if abs(horiz[0]) > 0.3 else -0.4, 1.65, c[2]])
    room_pos[0] = -0.4
    return {"room": {"pos": room_pos.tolist(), "look": [float(c[0]), float(min(max(c[1], 1.4), 3.2)), float(c[2])], "fov": 70},
            "close": {"pos": (fp + fn * 0.5).tolist(), "look": fp.tolist(), "fov": 70}, "mid": {"pos": (fp + fn * 1.6).tolist(), "look": fp.tolist(), "fov": 70}, "center": c.tolist()}


def clear_view(surf, cam, target, n=24, margin=0.02):
    """True when the straight line cam -> target stays outside the rock (signed distance to the nearest surface samples > margin)."""
    ts = np.linspace(0.0, 0.92, n)[:, None]
    pts = cam[None] + (target - cam)[None] * ts
    q, nn = surf.project(pts, k=4)
    return bool(np.all(np.sum((pts - q) * nn, axis=1) > margin))


def pick_close(surf, cands, rng, dist=0.5, tries=400):
    """A 0.5 m viewpoint on one of the candidate points (n,3) with an unobstructed line of sight; tilts off the normal if needed."""
    best = None
    ids = rng.permutation(len(cands))[:tries]
    for i in ids:
        p = cands[i]
        q, nn = surf.project(p[None])
        p, n = q[0], nn[0]
        t = norm(np.cross(n, [0.0, 1.0, 0.0]))
        for tilt in (0.0, 0.5, -0.5, 0.9, -0.9):
            d = norm(n + t * tilt)
            cam = p + d * dist
            if clear_view(surf, cam, p):
                return p, cam, n
    return None
