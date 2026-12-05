"""Chamber shell for the grown-theater worlds: a theater/cave hybrid cavity as a signed field, fractured by joint sets, meshed.

Coordinates as the rest of the world: metres, +Y up, screen wall at z=-6 facing +Z, spawn at the origin.  The field f is negative inside
the cavity (the room), positive in rock.

  base cavity d0      plan that widens and curves away from the screen wall, a vault (higher in the middle, higher toward the back),
                      a flat floor at the spawn that rakes up (steps or a ramp) toward the back, rounded back corners.
  meso warp           smooth low-frequency displacement of the walls and ceiling (decimetre to metre relief).
  fracture            three joint sets (a near-horizontal bedding set with thin layers, two steep sets, spacing lognormal-irregular)
                      cut space into parallelepiped cells; a cell is removed (part of the cavity) when the base field at its centre plus a
                      per-cell random breakout depth is negative.  The surface is then made of the joint planes: ledges, facets and
                      overhangs, not noise.  Conchoidal chips are spheres scooped out of the surface afterwards.
  protection          amplitude mask a(p): zero on the screen wall and for ~1.2 m around it (fading in to ~3.6 m), zero on the floor and
                      the lowest 0.35 m of walls.  Where a is zero the field is the plain base cavity.
"""
import numpy as np
from scipy import ndimage

H_VOX = 0.06
GRID_LO = np.array([-8.2, -0.5, -6.5])
GRID_HI = np.array([8.2, 7.2, 8.0])

CHAMBERS = {
    # more theater: fan-shaped plan, stepped raked floor, vault, subdued relief (thin layers, shallow breakout)
    "theater": dict(seed=101, w0=4.0, wfan=1.3, fan_pow=1.5, curve=0.0, H0=3.6, Hback=5.2, vault=0.7, floor="steps", zr0=1.8, n_steps=3, riser=0.14, tread=1.35,
                    amp=0.6, warp=0.35, ledge=0.20, bias=0.04, spacing=(0.40, 0.70, 0.95), jitter=0.30, chips=14, tilt0=6.0),
    # in between
    "mixed": dict(seed=202, w0=4.0, wfan=1.0, fan_pow=1.4, curve=0.9, H0=3.6, Hback=5.4, vault=0.9, floor="ramp", zr0=2.0, ramp_rise=0.45, amp=0.85, warp=0.50,
                  ledge=0.25, bias=0.06, spacing=(0.34, 0.60, 0.85), jitter=0.40, chips=26, tilt0=9.0),
    # more cave: curved plan, bigger overbreak and warp, chunkier blocks, uneven ceiling
    "cave": dict(seed=303, w0=4.0, wfan=1.2, fan_pow=1.2, curve=1.8, H0=3.6, Hback=5.8, vault=1.2, floor="ramp", zr0=2.2, ramp_rise=0.4, amp=1.15, warp=0.80,
                 ledge=0.33, bias=0.10, spacing=(0.45, 0.80, 1.10), jitter=0.50, chips=40, tilt0=12.0),
}


def smoothstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def smin(a, b, k):
    h = np.maximum(k - np.abs(a - b), 0) / k
    return np.minimum(a, b) - h * h * k / 4


def smax(a, b, k):
    return -smin(-a, -b, k)


class Chamber:
    def __init__(self, C, h=H_VOX):
        self.C = dict(C)
        self.h = h
        self.rng = np.random.default_rng(self.C["seed"])
        self.ax = [np.arange(GRID_LO[i], GRID_HI[i] + 1e-9, h, dtype=np.float32) for i in range(3)]
        self.shape = tuple(len(a) for a in self.ax)
        self._warp_init()
        self._joint_init()

    # ---- base cavity ------------------------------------------------------------------------------------------------------
    def tz(self, z):
        return np.clip((z + 6.0) / 12.0, 0, 1)

    def half_width(self, z):
        C = self.C
        return C["w0"] + C["wfan"] * self.tz(z) ** C["fan_pow"]

    def center_x(self, z):
        return self.C["curve"] * self.tz(z) ** 2

    def floor_solid(self, x, y, z):
        """Signed distance of the floor solid (negative inside rock below the floor): flat at y=0 up to zr0, then steps or a ramp."""
        C = self.C
        zr0 = C["zr0"]
        if C["floor"] == "steps":
            d = y - 0.0  # the base slab: solid below y=0
            for i in range(C["n_steps"]):
                zi = zr0 + i * C["tread"]
                hi = (i + 1) * C["riser"]
                d = np.minimum(d, np.maximum(zi - z, y - hi))
            return d
        slope = C["ramp_rise"] / (6.0 - zr0)
        yf = np.clip(z - zr0, 0, None) * slope
        return (y - yf) / np.sqrt(1 + slope ** 2 * (z > zr0))

    def base(self, x, y, z):
        C = self.C
        t = self.tz(z)
        w = self.half_width(z)
        slope = C["wfan"] * C["fan_pow"] * t ** (C["fan_pow"] - 1) / 12.0
        cx = self.center_x(z)
        dx = (np.abs(x - cx) - w) / np.sqrt(1 + slope ** 2 + (2 * C["curve"] * t / 12.0) ** 2)
        Hz = C["H0"] + (C["Hback"] - C["H0"]) * t ** 1.4
        xr = np.clip((x - cx) / w, -1, 1)
        ceil = Hz - C["vault"] * t * xr ** 2
        dc = (y - ceil) / 1.12
        df = -self.floor_solid(x, y, z)  # cavity is above the floor solid
        dzf = -6.0 - z
        dzb = z - 6.0
        d = smax(dx, dc, 0.7)
        d = smax(d, dzb, 0.9)
        d = np.maximum(d, df)
        d = np.maximum(d, dzf)
        return d

    # ---- meso warp --------------------------------------------------------------------------------------------------------
    def _warp_init(self):
        r = np.random.default_rng(self.C["seed"] + 1)
        K = []
        for _ in range(7):
            k = r.normal(size=3)
            k /= np.linalg.norm(k)
            K.append((k * 2 * np.pi / r.uniform(2.8, 7.0), r.uniform(0, 2 * np.pi), r.uniform(0.5, 1.0)))
        self.wk = K
        self.wnorm = sum(a for _, _, a in K) ** -1 * 2.2

    def warp(self, x, y, z):
        s = 0.0
        for k, ph, a in self.wk:
            s = s + a * np.sin(k[0] * x + k[1] * y + k[2] * z + ph)
        return s * self.wnorm * self.C["warp"]

    # ---- protection mask --------------------------------------------------------------------------------------------------
    def amp_mask(self, x, y, z):
        dx = np.maximum(np.abs(x) - 3.5, 0)
        dy = np.maximum(np.maximum(-0.5 - y, y - 4.6), 0)
        dz = np.maximum(z + 6.0, 0)
        dist = np.sqrt(dx * dx + dy * dy + dz * dz)
        return smoothstep(1.2, 3.6, dist) * smoothstep(0.35, 1.6, y)

    def base_w(self, x, y, z):
        return self.base(x, y, z) + self.warp(x, y, z) * self.amp_mask(x, y, z)

    # ---- joint sets -------------------------------------------------------------------------------------------------------
    def _joint_init(self):
        C = self.C
        r = np.random.default_rng(C["seed"] + 2)
        t0 = np.radians(C["tilt0"])
        az0 = r.uniform(0, 2 * np.pi)
        n0 = np.array([np.sin(t0) * np.cos(az0), np.cos(t0), np.sin(t0) * np.sin(az0)])  # near-horizontal bedding
        a1 = np.radians(r.uniform(15, 40))
        dip1 = np.radians(r.uniform(32, 55))
        n1 = np.array([np.cos(a1) * np.sin(dip1), np.cos(dip1), np.sin(a1) * np.sin(dip1)])
        a2 = a1 + np.radians(r.uniform(55, 95))
        dip2 = np.radians(r.uniform(32, 55))
        n2 = np.array([np.cos(a2) * np.sin(dip2), np.cos(dip2), np.sin(a2) * np.sin(dip2)])
        self.N = np.array([n0, n1, n2]) / np.linalg.norm([n0, n1, n2], axis=1)[:, None]
        self.Ninv = np.linalg.inv(self.N)
        corners = np.array([[x, y, z] for x in (GRID_LO[0], GRID_HI[0]) for y in (GRID_LO[1], GRID_HI[1]) for z in (GRID_LO[2], GRID_HI[2])])
        self.bounds = []
        for k in range(3):
            tt = corners @ self.N[k]
            lo, hi = tt.min() - 3.0, tt.max() + 3.0
            s = C["spacing"][k]
            widths = s * np.exp(C["jitter"] * r.normal(size=int((hi - lo) / (0.3 * s)) + 8))
            widths = np.clip(widths, 0.35 * s, 3.0 * s)
            b = lo - r.uniform(0, s) + np.concatenate([[0], np.cumsum(widths)])
            self.bounds.append(b[b < hi + s])
        self.cell_r = r.uniform(-1, 1, size=tuple(len(b) - 1 for b in self.bounds)).astype(np.float32)
        self.cell_r2 = r.uniform(0, 1, size=self.cell_r.shape).astype(np.float32)

    def cell_removed(self):
        """Boolean table over slab-index triples: the cell is part of the cavity."""
        C = self.C
        mids = [0.5 * (b[:-1] + b[1:]) for b in self.bounds]
        g = np.meshgrid(*mids, indexing="ij")
        T = np.stack([a.reshape(-1) for a in g], -1)  # (n, 3) in joint coordinates
        P = T @ self.Ninv.T  # world centres (N @ p = t  =>  p = Ninv @ t)
        a = self.amp_mask(P[:, 0], P[:, 1], P[:, 2])
        d = self.base_w(P[:, 0], P[:, 1], P[:, 2])
        r = self.cell_r.reshape(-1)
        # breakout depth: signed, scaled by the mask and the variant's ledge depth; bias shifts toward overbreak (a larger room)
        thr = a * (C["amp"] * C["ledge"] * r + C["bias"])
        return (d + thr < 0).reshape(self.cell_r.shape)

    # ---- the field --------------------------------------------------------------------------------------------------------
    def field(self, log=print, chips=None, redistance=True):
        """chips: optional [(centre, radius)] to scoop instead of drawing new ones (so a finer grid reproduces a coarser grid's chips)."""
        C = self.C
        removed = self.cell_removed()
        nb = [len(b) - 1 for b in self.bounds]
        X, Y, Z = self.ax
        f = np.empty(self.shape, np.float32)
        step = 32
        for z0 in range(0, self.shape[2], step):
            zs = Z[z0:z0 + step]
            x, y, z = np.meshgrid(X, Y, zs, indexing="ij")
            d0 = self.base_w(x, y, z).astype(np.float32)
            a = self.amp_mask(x, y, z).astype(np.float32)
            band = (np.abs(d0) < 1.1) & (a > 0.0)
            fc = d0.copy()
            if band.any():
                P = np.stack([x[band], y[band], z[band]], 1)
                t = P @ self.N.T
                idx = [np.clip(np.searchsorted(self.bounds[k], t[:, k], side="right") - 1, 0, nb[k] - 1) for k in range(3)]
                best = np.full(len(P), 1.0, np.float32)
                for di in (-1, 0, 1):
                    for dj in (-1, 0, 1):
                        for dk in (-1, 0, 1):
                            ii = [np.clip(idx[0] + di, 0, nb[0] - 1), np.clip(idx[1] + dj, 0, nb[1] - 1), np.clip(idx[2] + dk, 0, nb[2] - 1)]
                            rem = removed[ii[0], ii[1], ii[2]]
                            if not rem.any():
                                continue
                            dd = None
                            for k in range(3):
                                lo = self.bounds[k][ii[k]]
                                hi = self.bounds[k][ii[k] + 1]
                                m = np.maximum(lo - t[:, k], t[:, k] - hi)
                                dd = m if dd is None else np.maximum(dd, m)
                            best = np.where(rem, np.minimum(best, dd), best)
                best = np.where(best < 0.99, best - 0.03, best)  # inflate cells a little so shared faces between removed cells are interior
                ab = a[band]
                fb = ab * np.clip(best, -1.0, 1.0) + (1 - ab) * d0[band]
                fc[band] = fb
            f[:, :, z0:z0 + step] = fc
        f[0], f[-1] = 1.0, 1.0
        f[:, 0], f[:, -1] = 1.0, 1.0
        f[:, :, 0], f[:, :, -1] = 1.0, 1.0
        self.f = f
        self._chips(log, chips)
        self._connect(log)
        if redistance:
            self._redistance()
        return f

    def _chips(self, log, given=None):
        """Conchoidal chips: spheres scooped out of the fractured surface (outside the protected zone)."""
        C = self.C
        n = C["chips"]
        self.chip_spec = []
        if n <= 0:
            return
        f = self.f
        X, Y, Z = self.ax
        if given is None:
            r = np.random.default_rng(C["seed"] + 3)
            surf = np.argwhere((np.abs(f) < self.h * 0.6))
            pts = np.stack([X[surf[:, 0]], Y[surf[:, 1]], Z[surf[:, 2]]], 1)
            a = self.amp_mask(pts[:, 0], pts[:, 1], pts[:, 2])
            ok = a > 0.9
            pts, ij = pts[ok], surf[ok]
            if len(pts) == 0:
                return
            sel = r.choice(len(pts), size=min(n, len(pts)), replace=False)
            gx, gy, gz = np.gradient(f, self.h)
            spec = []
            for s in sel:
                i, j, k = ij[s]
                g = np.array([gx[i, j, k], gy[i, j, k], gz[i, j, k]])
                g /= np.linalg.norm(g) + 1e-9  # points into rock
                rad = r.uniform(0.22, 0.5)
                spec.append((pts[s] + g * rad * r.uniform(0.86, 0.94), rad))  # shallow dish: depth 6-14 % of the radius
        else:
            spec = list(given)
        self.chip_spec = [(np.asarray(c, float), float(rad)) for c, rad in spec]
        for c, rad in self.chip_spec:
            lo = np.maximum(((c - rad - 0.1 - GRID_LO) / self.h).astype(int), 0)
            hi = np.minimum(((c + rad + 0.1 - GRID_LO) / self.h).astype(int) + 2, np.array(self.shape))
            sl = (slice(lo[0], hi[0]), slice(lo[1], hi[1]), slice(lo[2], hi[2]))
            xx, yy, zz = np.meshgrid(X[sl[0]], Y[sl[1]], Z[sl[2]], indexing="ij")
            sd = np.sqrt((xx - c[0]) ** 2 + (yy - c[1]) ** 2 + (zz - c[2]) ** 2) - rad
            f[sl] = np.minimum(f[sl], sd.astype(np.float32))
        f[0], f[-1] = 1.0, 1.0
        f[:, 0], f[:, -1] = 1.0, 1.0
        f[:, :, 0], f[:, :, -1] = 1.0, 1.0

    def _connect(self, log):
        """Keep only the cavity component that holds the spawn; sealed pockets in the rock become rock."""
        inside = self.f < 0
        lab, n = ndimage.label(inside)
        ij = [int(np.searchsorted(self.ax[i], v)) for i, v in enumerate((0.0, 1.5, 0.0))]
        keep = lab[tuple(ij)]
        assert keep > 0, "spawn is not inside the cavity"
        out = inside & (lab != keep)
        self.f[out] = 0.02
        log(f"  cavity components: {n}; sealed pockets removed: {int(out.sum())} voxels")

    def _redistance(self):
        """The box-SDF union is only a distance near the surface; the rib band needs true distance to the rock, so take it from an exact
        Euclidean distance transform of the cavity mask (f<0), keeping f itself within a voxel of the surface."""
        inside = self.f < 0
        d_in = ndimage.distance_transform_edt(inside).astype(np.float32) * self.h
        d_out = ndimage.distance_transform_edt(~inside).astype(np.float32) * self.h
        fd = d_out - d_in
        near = np.abs(self.f) < 1.5 * self.h
        fd[near] = self.f[near]
        self.fd = fd

    # ---- interpolation ----------------------------------------------------------------------------------------------------
    def sample(self, p):
        """Trilinear f at world points (n,3); points outside the grid read as rock (+1)."""
        g = (np.asarray(p, float) - GRID_LO) / self.h
        return ndimage.map_coordinates(self.fd, g.T, order=1, mode="nearest")

    def grad(self, p, e=0.15):
        p = np.asarray(p, float)
        out = np.zeros_like(p)
        for i in range(3):
            d = np.zeros(3); d[i] = e
            out[:, i] = (self.sample(p + d) - self.sample(p - d)) / (2 * e)
        n = np.linalg.norm(out, axis=1)[:, None]
        return out / np.maximum(n, 1e-9)

    # ---- mesh -------------------------------------------------------------------------------------------------------------
    def mesh(self, target_tris=40000, log=print):
        from skimage.measure import marching_cubes
        import fast_simplification as fs
        v, F, _, _ = marching_cubes(self.f, 0.0, spacing=(self.h, self.h, self.h))
        v = v + GRID_LO
        log(f"  marching cubes: {len(F)} triangles, {len(v)} vertices")
        # orientation: faces must face the cavity (toward decreasing f)
        tri = v[F]
        n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        c = tri.mean(1)
        g = self.grad(c[:: max(1, len(c) // 2000)])
        s = np.sign((n[:: max(1, len(c) // 2000)] * g).sum(1)).mean()
        if s > 0:
            F = F[:, ::-1]
        red = 1.0 - target_tris / len(F)
        v2, F2 = fs.simplify(v.astype(np.float32), F.astype(np.uint32), target_reduction=max(0.0, red), agg=7)
        log(f"  decimated to {len(F2)} triangles")
        return v2.astype(np.float64), F2.astype(np.int64)


def flat_split(v, F, floor_normal=0.93, floor_max_y=1.2):
    """Flat-shaded triangle soup split into floor (up-facing near the ground) and rock. Returns (pos, nrm, idx) per group."""
    tri = v[F]
    n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    area = np.linalg.norm(n, axis=1)
    n = n / np.maximum(area, 1e-12)[:, None]
    good = area > 1e-9
    isfloor = (n[:, 1] > floor_normal) & (tri[:, :, 1].max(1) < floor_max_y)
    out = {}
    for name, sel in (("floor", good & isfloor), ("rock", good & ~isfloor)):
        t = tri[sel]
        nn = n[sel]
        pos = t.reshape(-1, 3)
        nrm = np.repeat(nn, 3, axis=0)
        idx = np.arange(len(pos)).reshape(-1, 3)
        out[name] = (pos, nrm, idx)
    return out
