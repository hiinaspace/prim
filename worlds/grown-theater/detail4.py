"""Tiling micro-detail for grown-theater iteration 4: periodic tiles computed with numpy, no third-party textures.

A tile is an n x n image that wraps in both directions and covers `size_m` metres, so 1024 px over 0.8 m is 1280 texels/m. Tangent-space
convention (matches the glTF writer): red = n.T with T = +u, green = n.B with B = image-up (-v), blue = n.N.

  rock_tile    layered crystalline stone: voronoi crystal facets (cell-wise normal tilt, fine cell borders, per-cell tone, a sparse subset with
               a thin-film-like hue gradient across the cell), a coarser druse of larger crystals in patches, a fine grain, and bedding laminae
               along u (grooves at bed boundaries, per-bed tone, a few long thin veins), all as piecewise-constant tilts plus grooves
  floor_tile   polished cut stone: very fine crystal grain with small tilts, a few capillary veins along u
Returns dict(normal=uint8 (n,n,3), albedo=uint8 (n,n,3) a MULTIPLIER (white = no change, mean about 0.8), stats).
"""
import numpy as np
from scipy.spatial import cKDTree
from scipy import ndimage


def pix_grid(n):
    g = (np.arange(n) + 0.5) / n
    return np.meshgrid(g, g)  # x (cols, u), y (rows, v)


def voronoi(n, cx, cy, seed, jitter=0.9):
    """Periodic jittered-grid voronoi on the unit torus with cx x cy cells. Returns (cell_id (n,n), d1, d2, to_centre (n,n,2), cell_xy (cells,2)).
    Distances are in tile units (1 = the whole tile) measured in a square metric, so cx != cy gives elongated cells."""
    rng = np.random.default_rng(seed)
    gx, gy = np.meshgrid((np.arange(cx) + 0.5) / cx, (np.arange(cy) + 0.5) / cy)
    px = gx + (rng.random(gx.shape) - 0.5) * jitter / cx
    py = gy + (rng.random(gy.shape) - 0.5) * jitter / cy
    pts = np.stack([px.ravel(), py.ravel()], 1)
    shifts = np.array([(i, j) for i in (-1, 0, 1) for j in (-1, 0, 1)], float)
    allp = (pts[None] + shifts[:, None]).reshape(-1, 2)
    tree = cKDTree(allp)
    X, Y = pix_grid(n)
    q = np.stack([X.ravel(), Y.ravel()], 1)
    d, i = tree.query(q, k=2, workers=-1)
    cell = (i[:, 0] % len(pts)).reshape(n, n)
    c = allp[i[:, 0]] - q
    return cell, d[:, 0].reshape(n, n), d[:, 1].reshape(n, n), c.reshape(n, n, 2), pts


def smooth_periodic(n, wave_lo, wave_hi, seed):
    """Periodic band-limited noise via FFT (unit std), wavelengths in tile fractions."""
    rng = np.random.default_rng(seed)
    F = np.fft.fft2(rng.normal(size=(n, n)))
    k = np.hypot(*np.meshgrid(np.fft.fftfreq(n), np.fft.fftfreq(n)))
    g = np.exp(-0.5 * (np.log(np.maximum(k, 1e-6) * np.sqrt(wave_lo * wave_hi)) / 0.6) ** 2)
    g[0, 0] = 0
    a = np.real(np.fft.ifft2(F * g))
    return a / a.std()


def tilt_vectors(m, rng, lo_deg, hi_deg):
    th = np.radians(rng.uniform(lo_deg, hi_deg, m))
    ph = rng.uniform(0, 2 * np.pi, m)
    s = np.tan(th)
    return np.stack([s * np.cos(ph), s * np.sin(ph)], 1)


def groove(e, w, depth):
    """Slope magnitude along the direction toward the cell centre for a groove of width w and depth (in tile units of height) at edge distance e."""
    t = np.clip(1 - e / w, 0, 1)
    return depth * 2 * t / w * (t > 0)


def to_normal(sx, sy, strength=1.0):
    nx, ny = -sx * strength, -sy * strength
    nz = np.ones_like(nx)
    nn = np.sqrt(nx * nx + ny * ny + nz * nz)
    return np.stack([nx / nn, ny / nn, nz / nn], -1)


def pack(n3):
    return ((n3 * 0.5 + 0.5) * 255 + 0.5).clip(0, 255).astype(np.uint8)


def hue_tint(phase, sat):
    """A thin-film-like colour multiplier from a phase (radians): hue wheel mapped onto muted channel factors, white at sat 0."""
    r = 0.5 + 0.5 * np.cos(phase)
    g = 0.5 + 0.5 * np.cos(phase - 2.094)
    b = 0.5 + 0.5 * np.cos(phase + 2.094)
    c = np.stack([r, g, b], -1)
    c = c / c.max(-1, keepdims=True)
    return 1 - sat[..., None] * (1 - c)


def rock_tile(n=1024, size_m=0.8, seed=4, film_frac=0.08):
    """Layered crystalline stone tile. All lengths scale with size_m so that a different tile size changes only the world scale."""
    rng = np.random.default_rng(seed)
    X, Y = pix_grid(n)
    sx = np.zeros((n, n))
    sy = np.zeros((n, n))
    tone = np.ones((n, n))
    col = np.ones((n, n, 3))
    m = lambda cm: cm / 100.0 / size_m  # centimetres -> tile units
    # 1. crystal facets: elongated along u (the bedding), about 2.2 x 1.6 cm
    cx, cy = int(round(1 / m(2.2))), int(round(1 / m(1.6)))
    cell, d1, d2, tc, pts = voronoi(n, cx, cy, seed + 1)
    nc = len(pts)
    tv = tilt_vectors(nc, rng, 5.0, 17.0)
    sx += tv[cell, 0]
    sy += tv[cell, 1]
    e = (d2 - d1) / 2
    ctr = tc / np.maximum(np.linalg.norm(tc, axis=2, keepdims=True), 1e-9)
    gw = m(0.28)
    gs = groove(e, gw, 0.5 * gw * 1.4)
    sx += gs * ctr[..., 0]
    sy += gs * ctr[..., 1]
    ctone = rng.uniform(0.78, 1.0, nc)
    tone *= ctone[cell]
    tone *= 1 - 0.55 * np.clip(1 - e / (m(0.16)), 0, 1)  # dark fine cell borders
    # thin-film: a sparse subset of cells with a hue that drifts across the cell
    film = rng.random(nc) < film_frac
    ph0 = rng.uniform(0, 2 * np.pi, nc)
    dirv = rng.normal(size=(nc, 2)); dirv /= np.linalg.norm(dirv, axis=1, keepdims=True)
    along = -(tc * dirv[cell]).sum(-1) / m(2.0)  # position across the cell along its own direction
    phase = ph0[cell] + 2.6 * along
    sat = np.where(film[cell], 0.28 * np.clip(1 - e / m(1.0), 0.35, 1), 0.0)
    col *= hue_tint(phase, sat)
    # 2. druse: bigger plate crystals in patches (about 5.5 cm), stronger tilts, clear borders
    mask = smooth_periodic(n, 0.18, 0.4, seed + 2)
    patch = ndimage.gaussian_filter(np.clip((mask - 0.35) * 3.0, 0, 1), 1.5)
    cell2, e1, e2, tc2, pts2 = voronoi(n, int(round(1 / m(6.0))), int(round(1 / m(4.5))), seed + 3, jitter=0.95)
    tv2 = tilt_vectors(len(pts2), rng, 14.0, 30.0)
    ee = (e2 - e1) / 2
    ctr2 = tc2 / np.maximum(np.linalg.norm(tc2, axis=2, keepdims=True), 1e-9)
    gw2 = m(0.45)
    g2 = groove(ee, gw2, 0.45 * gw2 * 1.6)
    sx = sx * (1 - patch) + patch * (tv2[cell2, 0] + g2 * ctr2[..., 0])
    sy = sy * (1 - patch) + patch * (tv2[cell2, 1] + g2 * ctr2[..., 1])
    t2 = rng.uniform(0.82, 1.0, len(pts2))[cell2] * (1 - 0.6 * np.clip(1 - ee / m(0.25), 0, 1))
    tone = tone * (1 - patch) + patch * t2
    film2 = rng.random(len(pts2)) < film_frac * 1.8
    ph2 = rng.uniform(0, 2 * np.pi, len(pts2))
    sat2 = patch * np.where(film2[cell2], 0.35, 0.0)
    col *= hue_tint(ph2[cell2] + 2.0 * (tc2[..., 0] / m(6.0)), sat2)
    # 3. fine grain
    cell3, f1, f2, tc3, pts3 = voronoi(n, int(round(1 / m(0.65))), int(round(1 / m(0.55))), seed + 4)
    tv3 = tilt_vectors(len(pts3), rng, 2.0, 6.0)
    sx += tv3[cell3, 0]
    sy += tv3[cell3, 1]
    tone *= rng.uniform(0.9, 1.0, len(pts3))[cell3]
    # 4. bedding laminae along u: grooves at bed boundaries, per-bed tilt and tone, wavy
    warp = (0.004 * np.sin(2 * np.pi * (2 * X + 0.31)) + 0.003 * np.sin(2 * np.pi * (3 * X + 0.77) + 1.1) + 0.0025 * np.sin(2 * np.pi * (5 * X + 0.12))) / size_m * 0.8
    yy = (Y + warp) % 1.0
    nb = int(round(1 / m(1.4)))
    widths = np.exp(0.55 * rng.normal(size=nb))
    edges = np.concatenate([[0], np.cumsum(widths) / widths.sum()])
    bed = np.clip(np.searchsorted(edges, yy, side="right") - 1, 0, nb - 1)
    btone = np.clip(0.93 + 0.07 * rng.normal(size=nb), 0.78, 1.0)
    btilt = rng.normal(size=nb) * 0.05
    bamp = np.exp(0.6 * rng.normal(size=nb))
    dist = np.minimum(yy - edges[bed], edges[bed + 1] - yy)
    lw = m(0.16)
    lam_g = np.clip(1 - dist / lw, 0, 1)
    side = np.where(yy - edges[bed] < edges[bed + 1] - yy, 1.0, -1.0)  # nearer the lower edge: surface slopes down toward it
    sy += btilt[bed] + side * (-0.55) * bamp[bed] * lam_g
    tone *= btone[bed] * (1 - 0.35 * lam_g * np.clip(bamp[bed] - 0.7, 0, 1))
    # a few long thin veins along u: wander with integer wave numbers (periodic)
    for i in range(5):
        y0 = rng.random()
        wv = sum(rng.uniform(0.002, 0.008) / size_m * 0.8 * np.sin(2 * np.pi * (k * X + rng.random())) for k in (1, 2, 4))
        dv = np.abs(((Y - y0 - wv + 0.5) % 1.0) - 0.5)
        vw = m(rng.uniform(0.08, 0.22))
        v = np.clip(1 - dv / vw, 0, 1)
        sy += (np.where((Y - y0 - wv) % 1.0 < 0.5, 1, -1)) * 0.45 * v
        tone = tone * (1 - v) + v * 1.0  # bright calcite vein: full white multiplier
        col = col * (1 - v[..., None]) + v[..., None] * np.array([1.0, 1.0, 0.97])
    sx = np.clip(sx, -0.75, 0.75)
    sy = np.clip(sy, -0.75, 0.75)
    alb = np.clip(tone[..., None] * col, 0.2, 1.0) ** 1.0
    return dict(normal=pack(to_normal(sx, sy)), albedo=(alb * 255 + 0.5).astype(np.uint8), mean_albedo=float(alb.mean()),
                max_tilt_deg=float(np.degrees(np.arctan(np.hypot(sx, sy).max()))), cells=dict(crystal=nc, druse=len(pts2), grain=len(pts3), beds=nb))


def floor_tile(n=1024, size_m=1.0, seed=8):
    """Polished stone: very fine crystal grain with small tilts (a polished surface shows them as sparkle in the reflection), faint tone grain,
    a few capillary veins along u."""
    rng = np.random.default_rng(seed)
    X, Y = pix_grid(n)
    m = lambda cm: cm / 100.0 / size_m
    sx = np.zeros((n, n)); sy = np.zeros((n, n)); tone = np.ones((n, n))
    cell, d1, d2, tc, pts = voronoi(n, int(round(1 / m(1.0))), int(round(1 / m(0.8))), seed + 1)
    tv = tilt_vectors(len(pts), rng, 0.6, 2.6)
    sx += tv[cell, 0]; sy += tv[cell, 1]
    e = (d2 - d1) / 2
    ctr = tc / np.maximum(np.linalg.norm(tc, axis=2, keepdims=True), 1e-9)
    gs = groove(e, m(0.12), 0.12 * m(0.12) * 4.0)
    sx += gs * ctr[..., 0]; sy += gs * ctr[..., 1]
    tone *= rng.uniform(0.9, 1.0, len(pts))[cell] * (1 - 0.3 * np.clip(1 - e / m(0.1), 0, 1))
    cell2, e1, e2, tc2, pts2 = voronoi(n, int(round(1 / m(4.0))), int(round(1 / m(3.0))), seed + 2)
    tv2 = tilt_vectors(len(pts2), rng, 0.3, 1.2)
    sx += tv2[cell2, 0]; sy += tv2[cell2, 1]
    tone *= rng.uniform(0.93, 1.0, len(pts2))[cell2]
    for i in range(6):
        y0 = rng.random()
        wv = sum(rng.uniform(0.004, 0.012) / size_m * 0.8 * np.sin(2 * np.pi * (k * X + rng.random())) for k in (1, 2, 3))
        dv = np.abs(((Y - y0 - wv + 0.5) % 1.0) - 0.5)
        v = np.clip(1 - dv / m(rng.uniform(0.05, 0.14)), 0, 1)
        sy += np.where((Y - y0 - wv) % 1.0 < 0.5, 1, -1) * 0.18 * v
        tone = tone * (1 - 0.45 * v)  # dark hairline vein (a multiplier cannot brighten)
    alb = np.clip(tone, 0.2, 1.0)
    col = np.stack([alb, alb, alb], -1)
    return dict(normal=pack(to_normal(sx, sy)), albedo=(col * 255 + 0.5).astype(np.uint8), mean_albedo=float(alb.mean()),
                max_tilt_deg=float(np.degrees(np.arctan(np.hypot(sx, sy).max()))))


def shade(normal_u8, light=(0.5, 0.6, 0.62)):
    """Quick lambert preview of a tangent-space normal tile (light in tangent space)."""
    n = normal_u8.astype(np.float64) / 255 * 2 - 1
    l = np.array(light) / np.linalg.norm(light)
    return np.clip((n @ l), 0, 1)
