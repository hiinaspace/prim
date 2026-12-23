"""Shared pieces for the vine auditions (Round 1): cut a wall section from the R3 cave, sample its surface, build tube/ribbon
geometry that hugs it, bake the vines' glow onto the rock's emissive texture, and write a PRIM_world glb.

The rock section is a stand-in (the rock is being rebuilt in parallel); only the surface (low-poly mesh + object-space normal
map + AO) is used. Nothing here depends on the rock builder's code except rock_bake.rasterize_uv_attributes and glb3_out."""
import io, json, sys
from pathlib import Path
import numpy as np
from PIL import Image
from scipy.spatial import cKDTree

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
from glbread import load_rock  # noqa: E402

# wall + left half of the ceiling, 4 m along the wall, 1.5 m beyond the cut at the screen side is kept clear (screen wall at z=-6)
SECTION_BOX = (-5.4, -0.4, -0.2, 6.0, -2.5, 1.5)  # x0 x1 y0 y1 z0 z1


def img(b, mode="RGB"):
    return np.asarray(Image.open(io.BytesIO(b)).convert(mode))


def cut_section(rock, box=SECTION_BOX):
    pos, nrm, uv, idx = rock["pos"], rock["nrm"], rock["uv"], rock["idx"]
    c = pos[idx].mean(1)
    m = ((c[:, 0] > box[0]) & (c[:, 0] < box[1]) & (c[:, 1] > box[2]) & (c[:, 1] < box[3]) & (c[:, 2] > box[4]) & (c[:, 2] < box[5]))
    f = idx[m]
    used, inv = np.unique(f, return_inverse=True)
    return dict(pos=pos[used].astype(np.float32), nrm=nrm[used].astype(np.float32), uv=uv[used].astype(np.float32), idx=inv.reshape(-1, 3))


def norm(v):
    return v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1e-12)


class Surface:
    """Dense area-weighted samples of the section mesh with normal, uv and baked AO; project() snaps points onto it."""

    def __init__(self, sec, orm_rgb, spacing=0.012, seed=7):
        rng = np.random.default_rng(seed)
        P, N, UV, F = sec["pos"], sec["nrm"], sec["uv"], sec["idx"]
        tri = P[F]
        area = 0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)
        self.area = float(area.sum())
        n = np.maximum(1, np.round(area / spacing ** 2 + rng.random(len(F)) - 0.5).astype(int))
        ti = np.repeat(np.arange(len(F)), n)
        r1, r2 = rng.random(len(ti)), rng.random(len(ti))
        s = np.sqrt(r1)
        w = np.stack([1 - s, s * (1 - r2), s * r2], 1)
        self.tri = ti
        self.pos = np.einsum("ij,ijk->ik", w, P[F[ti]])
        self.nrm = norm(np.einsum("ij,ijk->ik", w, N[F[ti]]))
        self.uv = np.einsum("ij,ijk->ik", w, UV[F[ti]])
        res = orm_rgb.shape[0]
        px = np.clip((self.uv[:, 0] * res).astype(int), 0, res - 1)
        py = np.clip((self.uv[:, 1] * res).astype(int), 0, res - 1)
        self.ao = orm_rgb[py, px, 0] / 255.0
        self.tree = cKDTree(self.pos)
        self.sec = sec

    def project(self, p, k=6):
        """Nearest-surface point (plane fit through k samples) and its normal. p: (n,3)."""
        p = np.atleast_2d(p)
        d, i = self.tree.query(p, k=k)
        nn = norm(self.nrm[i].sum(1))
        c = self.pos[i].mean(1)
        q = p - nn * np.sum((p - c) * nn, axis=1, keepdims=True)
        return q, nn

    def sample_where(self, mask, n, rng):
        ids = np.nonzero(mask)[0]
        return rng.choice(ids, size=min(n, len(ids)), replace=False)


# ---------------------------------------------------------------- geometry builders
class MeshBuf:
    def __init__(self):
        self.P, self.N, self.UV, self.I = [], [], [], []
        self.n = 0

    def add(self, p, nrm, uv, idx):
        self.P.append(np.asarray(p, np.float32)); self.N.append(np.asarray(nrm, np.float32)); self.UV.append(np.asarray(uv, np.float32))
        self.I.append(np.asarray(idx, np.int64) + self.n)
        self.n += len(p)

    def path(self, P, N, R, U, k=None, sink=0.4):
        """Tapered half-round tube (k arc segments, or a flat ribbon for thin radii) along P (n,3) lying on a surface with normals N.
        R radius (n,), U glow coordinate (n,) -> uv.x. The tube centre sits sink*r above the surface, so it reads as growing out of the rock."""
        P, N, R, U = (np.asarray(a, np.float64) for a in (P, N, R, U))
        n = len(P)
        if n < 2:
            return
        T = np.gradient(P, axis=0)
        T = norm(T - N * np.sum(T * N, axis=1, keepdims=True))
        B = norm(np.cross(N, T))
        if k is None:
            k = 1 if R.max() < 0.0016 else (2 if R.max() < 0.0035 else 4)
        ang = np.linspace(0.0, np.pi, k + 1)
        pts, nrms, uvs = [], [], []
        for j, a in enumerate(ang):
            d = np.cos(a) * B + np.sin(a) * N
            c = P + N * (R * sink)[:, None] + d * R[:, None]
            nn = d if k > 1 else N
            pts.append(c); nrms.append(nn if k > 1 else N + 0 * d); uvs.append(np.stack([U, np.full(n, 0.5)], 1))
        V = np.stack(pts, 1).reshape(-1, 3)           # (n, k+1, 3)
        Nn = np.stack(nrms, 1).reshape(-1, 3)
        UVv = np.stack(uvs, 1).reshape(-1, 2)
        ii = np.arange(n - 1)[:, None] * (k + 1) + np.arange(k)[None, :]
        a, b, c, d = ii.ravel(), ii.ravel() + 1, ii.ravel() + k + 2, ii.ravel() + k + 1
        I = np.stack([a, b, c, a, c, d], 1).reshape(-1, 3)
        self.add(V, norm(Nn), UVv, I)

    def leaf(self, base, dirv, nrm, length, width, u, lift=0.003, curl=0.0):
        """Small lanceolate leaf/bud (4-vertex rhomb with a raised midrib: 4 tris) lying along dirv on a surface with normal nrm."""
        base = np.atleast_2d(base); dirv = norm(np.atleast_2d(dirv)); nrm = np.atleast_2d(nrm)
        side = norm(np.cross(nrm, dirv))
        L = np.atleast_1d(length)[:, None]; W = np.atleast_1d(width)[:, None]
        u = np.broadcast_to(np.atleast_1d(u), (len(base),))
        p0 = base + nrm * lift
        mid = p0 + dirv * L * 0.45 + nrm * (lift + L * 0.14 + curl)
        pl = p0 + dirv * L * 0.40 + side * W * 0.5 + nrm * lift * 0.5
        pr = p0 + dirv * L * 0.40 - side * W * 0.5 + nrm * lift * 0.5
        tip = p0 + dirv * L + nrm * (lift + L * 0.2 * (1 + curl * 20))
        m = len(base)
        V = np.stack([p0, pl, pr, mid, tip], 1).reshape(-1, 3)
        nl = norm(nrm + side * 0.6); nr = norm(nrm - side * 0.6)
        Nn = np.stack([nrm, nl, nr, nrm, nrm], 1).reshape(-1, 3)
        UVv = np.stack([np.stack([u * 0.5, np.full(m, 0.5)], 1)] * 4 + [np.stack([u, np.full(m, 0.5)], 1)], 1).reshape(-1, 2)
        o = np.arange(m)[:, None] * 5
        I = np.concatenate([o + [0, 1, 3], o + [0, 3, 2], o + [1, 4, 3], o + [3, 4, 2]]).reshape(-1, 3)
        self.add(V, Nn, UVv, I)

    def cat(self):
        return (np.concatenate(self.P), np.concatenate(self.N), np.concatenate(self.UV), np.concatenate(self.I).reshape(-1, 3))

    @property
    def tris(self):
        return int(sum(len(i) for i in self.I))


def palette(stops_albedo, stops_emis, w=256):
    """Two (w,4,3) uint8 textures indexed by uv.x: albedo and emissive, from lists of (t, rgb)."""
    t = np.linspace(0, 1, w)

    def ramp(stops):
        ts = [s[0] for s in stops]
        out = np.stack([np.interp(t, ts, [s[1][c] for s in stops]) for c in range(3)], 1)
        return np.repeat(out[:, None, :], 4, axis=1)
    a = np.clip(ramp(stops_albedo), 0, 1) ** (1 / 2.2)
    e = np.clip(ramp(stops_emis), 0, 1) ** (1 / 2.2)
    return (a * 255 + 0.5).astype(np.uint8).transpose(1, 0, 2), (e * 255 + 0.5).astype(np.uint8).transpose(1, 0, 2)


def sample_path_emitters(P, N, glow, rgb, step=0.025, weight=1.0):
    """Emitter samples every `step` metres along a path; glow (n,) is the emission 0..1 along it."""
    seg = np.linalg.norm(np.diff(P, axis=0), axis=1)
    s = np.concatenate([[0], np.cumsum(seg)])
    if s[-1] < 1e-6:
        return []
    t = np.arange(0, s[-1], step)
    out = []
    for ti in t:
        j = min(np.searchsorted(s, ti), len(P) - 1)
        g = glow[j]
        if g > 0.02:
            out.append((P[j], N[j], np.asarray(rgb) * g * weight * step / 0.025))
    return out


# ---------------------------------------------------------------- baked light
def bake_light(sec, emit, tex=None, res=2048, R=0.24, lift=0.010, soft=0.02, gain=1.0):
    """Static bounce of the vines' glow onto the rock's UV1 texels (the rock material's emissive texture).
    emit: (pos (m,3), nrm (m,3), rgb (m,3) linear). Cosine on both ends, 1/(d^2+soft^2), smooth window to R. Emitters are lifted
    `lift` along their normal (a vine is a small area source, not a point on the surface). No occlusion test (see report)."""
    import rock_bake as rb
    pos, nrm, uv, idx = sec["pos"], sec["nrm"], sec["uv"], sec["idx"]
    tan = np.zeros((len(pos), 4), np.float32); tan[:, 0] = 1; tan[:, 3] = 1
    rast = rb.rasterize_uv_attributes(pos, nrm, tan, uv, idx.astype(np.int32), res=res)
    mask = rast["mask"]
    ys, xs = np.nonzero(mask)
    TP, TN = rast["pos"][ys, xs].astype(np.float64), rast["nrm"][ys, xs].astype(np.float64)
    refl = np.ones(len(TP))
    if tex is not None:  # receiver: the rock's high-res object-space normal, its albedo and its baked AO
        nh = tex["nrm"][ys, xs].astype(np.float64) / 255.0 * 2 - 1
        TN = norm(nh)
        alb = (tex["alb"][ys, xs].astype(np.float64) / 255.0) ** 2.2
        lum = alb @ np.array([0.3, 0.55, 0.15])
        refl = np.clip((lum / max(lum.mean(), 1e-6)) ** 0.7, 0.35, 2.0) * (0.35 + 0.65 * tex["orm"][ys, xs, 0] / 255.0)
    EP, EN, EC = (np.asarray(a, np.float64) for a in emit)
    EPl = EP + EN * lift
    et = cKDTree(EPl)
    out = np.zeros((len(TP), 3))
    CH = 20000
    for s in range(0, len(TP), CH):
        tp, tn = TP[s:s + CH], TN[s:s + CH]
        tt = cKDTree(tp)
        sm = tt.sparse_distance_matrix(et, R, output_type="ndarray")
        i, j, d = sm["i"], sm["j"], sm["v"]
        v = EPl[j] - tp[i]
        dd = np.maximum(d, 1e-6)[:, None]
        dirv = v / dd
        ct = np.clip(np.sum(dirv * tn[i], 1), 0, 1)           # receiver cosine
        ce = np.clip(np.sum(-dirv * EN[j], 1) * 0.8 + 0.2, 0, 1)  # emitter: hemisphere around its normal with a soft floor
        win = np.clip(1 - (d / R) ** 2, 0, 1) ** 2
        w = ct * ce * win / (d ** 2 + soft ** 2)
        for c in range(3):
            out[s:s + CH, c] = np.bincount(i, weights=w * EC[j, c], minlength=len(tp))
    out *= refl[:, None] * gain
    e = np.zeros((res, res, 3), np.float32)
    e[ys, xs] = out
    e = rb.dilate_uv_image(e, mask, radius_px=12)
    return e, mask


def tonemap_bake(e, mask, peak=0.55, knee=0.5, gain=1.0):
    """Linear emissive -> 0..1: normalise so the 99.7th percentile of lit texels is 1 (times gain), then a soft shoulder (`peak` = max output)."""
    lum = e.max(-1)[mask]
    ref = np.percentile(lum[lum > 0], 99.9) if (lum > 0).any() else 1.0
    x = e / max(ref, 1e-9) * gain / max(knee, 1e-6) * 0.5
    return peak * (1 - np.exp(-x))
