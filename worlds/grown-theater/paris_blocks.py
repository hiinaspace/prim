#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "pillow"]
# ///
"""Procedural Implicit Rock Blocks (after Paris et al. 2020, 'Modeling Rocky Scenery using Implicit Blocks')
with band-separated procedural fractographic relief and analytical smooth-intersection gradients.

Key findings from baseline replication & source-mining aparis69/Rock-fracturing:
  1. In blocks.cpp:35, Gradient() computes Signed(p - eps) - Signed(p + eps) = -grad(b) (pointing INWARD),
     so Signed(p + g * s) with s in [0, 0.65] INFLATES each convex block outward by 0..0.65 m! That outward
     inflation closes the ~0.6 m Poisson gap across fracture discs into tight, interlocking V-shaped crevices
     instead of floating shards.
  2. Table 1 uses ~14,500 Poisson samples in [-10, 10]^3 (min_dist ~ 0.68 m) and #D ~ 15..44 fracture discs
     so Polyhedral and Rhombohedral clusters stay packed rather than over-shattered.
  3. Volumetric block warping must stay band-limited (k <= 14, broad shelves/facets like rock1.png/rock2.png)
     below voxel Nyquist; finer cleavage steps and hackle (cm to mm scale) belong in the analytical UV1 normal
     bake and runtime shader, never in a coarse Marching Cubes grid.
  4. Fixes stubbed Polyhedral RandomSurface(), missing Tabular s/10 cross-joints (Paper Sec. 4.1), and
     triangulated ConvexHull duplicate coplanar plane over-rounding.
"""
from dataclasses import dataclass
import numpy as np
from scipy.spatial import ConvexHull, cKDTree


@dataclass
class ImplicitBlock:
    normals: np.ndarray      # (M, 3) outward unit plane normals
    offsets: np.ndarray      # (M,) plane offsets: d_k(p) = p @ n_k - offsets[k] (negative inside)
    smooth_r: float          # polynomial smooth-intersection radius
    bbox_lo: np.ndarray      # (3,) expanded AABB min (accounts for outward warp inflation)
    bbox_hi: np.ndarray      # (3,) expanded AABB max
    center: np.ndarray       # (3,) block anchor/centroid
    inscribed_r: float       # approximate inscribed radius at centroid
    phase_shift: np.ndarray  # (3,) per-block UV offset so adjacent blocks have independent relief


def _spectral_fbm(res: int, aniso_x: float, aniso_y: float, hurst: float,
                  k_min: float, k_max: float, rng: np.random.Generator) -> np.ndarray:
    fx = np.fft.fftfreq(res) * res
    fy = np.fft.fftfreq(res) * res
    kx, ky = np.meshgrid(fx, fy, indexing="xy")
    k = np.hypot(kx / aniso_x, ky / aniso_y)
    amp = np.where((k >= k_min) & (k <= k_max), np.maximum(k, 1.0) ** -(1.0 + hurst), 0.0)
    phase = rng.uniform(0.0, 2.0 * np.pi, (res, res))
    spec = amp * (np.cos(phase) + 1j * np.sin(phase))
    spec[0, 0] = 0.0
    fld = np.fft.ifft2(spec).real.astype(np.float32)
    fld -= fld.mean()
    return fld / np.maximum(fld.std(), 1e-6)


def make_meso_warp_maps(seed: int = 1337, res: int = 256) -> tuple[np.ndarray, np.ndarray]:
    """Band-limited meso-scale block warp maps in [0, 1] (matching rock1.png / rock2.png spectral band k=1..14
    so voxelization produces crisp stepped facets & crevices without Nyquist stipple).
    """
    rng = np.random.default_rng(seed)
    u = np.linspace(0.0, 1.0, res, endpoint=False, dtype=np.float32)
    uu, vv = np.meshgrid(u, u, indexing="xy")

    # Bed / general block warp: broad self-affine undulations + crisp stepped shelves
    b_low = _spectral_fbm(res, 1.8, 1.0, hurst=0.88, k_min=1.0, k_max=10.0, rng=rng)
    b_mid = 1.0 - np.abs(_spectral_fbm(res, 2.2, 1.2, hurst=0.82, k_min=2.0, k_max=14.0, rng=rng) * 0.65)
    w_u = _spectral_fbm(res, 1.5, 1.5, hurst=0.90, k_min=1.0, k_max=5.0, rng=rng)
    sc = 3.0 * vv + 1.0 * uu + 0.24 * w_u
    fr = sc - np.floor(sc)
    riser = np.clip(fr / 0.18, 0.0, 1.0)
    riser = riser * riser * (3.0 - 2.0 * riser)
    terrace = (riser - fr) * 0.45
    bed = 0.55 * b_low + 0.30 * b_mid + 0.55 * terrace
    lo, hi = np.percentile(bed, 1.5), np.percentile(bed, 98.5)
    bed_map = np.clip((bed - lo) / max(hi - lo, 1e-6), 0.0, 1.0).astype(np.float32)

    # Steep fracture warp: anisotropic directional cleavage ridges + strata steps (like rock2.png)
    s_low = _spectral_fbm(res, 1.0, 2.6, hurst=0.86, k_min=1.0, k_max=12.0, rng=rng)
    s_ridge = 1.0 - np.abs(_spectral_fbm(res, 0.9, 3.0, hurst=0.80, k_min=2.0, k_max=15.0, rng=rng) * 0.7)
    l_sc = 4.0 * vv + 0.20 * w_u
    l_fr = l_sc - np.floor(l_sc)
    l_riser = np.clip(l_fr / 0.16, 0.0, 1.0)
    l_riser = l_riser * l_riser * (3.0 - 2.0 * l_riser)
    steep = 0.52 * s_low + 0.36 * s_ridge + 0.50 * (l_riser - l_fr)
    lo, hi = np.percentile(steep, 1.5), np.percentile(steep, 98.5)
    steep_map = np.clip((steep - lo) / max(hi - lo, 1e-6), 0.0, 1.0).astype(np.float32)

    return bed_map, steep_map


def make_fractographic_relief(seed: int = 2026, res: int = 512) -> tuple[np.ndarray, np.ndarray]:
    """High-resolution fractographic relief maps in [0, 1] for analytical UV1 normal/curvature baking ONLY
    (contains crisp en-echelon cleavage steps, angular facet planes, and directional hackle ridges up to k=96).
    """
    rng = np.random.default_rng(seed)
    u = np.linspace(0.0, 1.0, res, endpoint=False, dtype=np.float32)
    uu, vv = np.meshgrid(u, u, indexing="xy")

    warp = _spectral_fbm(res, 1.8, 1.2, hurst=0.85, k_min=1.0, k_max=12.0, rng=rng)
    base_bed = _spectral_fbm(res, 2.2, 1.0, hurst=0.78, k_min=2.0, k_max=72.0, rng=rng)
    # Sharp en-echelon cleavage steps (two nested scales: 6x and 17x)
    sc1 = 6.0 * vv + 1.0 * uu + 0.26 * warp
    f1 = sc1 - np.floor(sc1)
    r1 = np.clip(f1 / 0.11, 0.0, 1.0); r1 = r1 * r1 * (3.0 - 2.0 * r1)
    sc2 = 17.0 * vv - 2.0 * uu + 0.18 * base_bed
    f2 = sc2 - np.floor(sc2)
    r2 = np.clip(f2 / 0.14, 0.0, 1.0); r2 = r2 * r2 * (3.0 - 2.0 * r2)
    hackle = 1.0 - np.abs(_spectral_fbm(res, 0.7, 3.2, hurst=0.68, k_min=6.0, k_max=96.0, rng=rng) * 0.7)
    bed = 0.36 * base_bed + 0.72 * (r1 - f1) + 0.28 * (r2 - f2) + 0.26 * hackle
    lo, hi = np.percentile(bed, 1.0), np.percentile(bed, 99.0)
    bed_map = np.clip((bed - lo) / max(hi - lo, 1e-6), 0.0, 1.0).astype(np.float32)

    base_steep = _spectral_fbm(res, 1.0, 2.8, hurst=0.76, k_min=2.0, k_max=72.0, rng=rng)
    ridge1 = 1.0 - np.abs(_spectral_fbm(res, 0.85, 3.6, hurst=0.72, k_min=3.0, k_max=64.0, rng=rng) * 0.75)
    ridge2 = 1.0 - np.abs(_spectral_fbm(res, 2.8, 0.9, hurst=0.74, k_min=4.0, k_max=48.0, rng=rng) * 0.7)
    lsc = 8.0 * vv + 0.22 * warp
    lf = lsc - np.floor(lsc)
    lr = np.clip(lf / 0.10, 0.0, 1.0); lr = lr * lr * (3.0 - 2.0 * lr)
    steep = 0.38 * base_steep + 0.44 * ridge1 + 0.20 * ridge2 + 0.65 * (lr - lf)
    lo, hi = np.percentile(steep, 1.0), np.percentile(steep, 99.0)
    steep_map = np.clip((steep - lo) / max(hi - lo, 1e-6), 0.0, 1.0).astype(np.float32)

    return bed_map, steep_map


def bilinear_periodic(tex: np.ndarray, u: np.ndarray, v: np.ndarray) -> np.ndarray:
    h, w = tex.shape
    uf = np.mod(u, 1.0) * w
    vf = np.mod(v, 1.0) * h
    i0 = np.floor(uf).astype(np.int32) % w
    j0 = np.floor(vf).astype(np.int32) % h
    i1 = (i0 + 1) % w
    j1 = (j0 + 1) % h
    du = uf - np.floor(uf)
    dv = vf - np.floor(vf)
    return ((1.0 - du) * (1.0 - dv) * tex[j0, i0] + du * (1.0 - dv) * tex[j0, i1] +
            (1.0 - du) * dv * tex[j1, i0] + du * dv * tex[j1, i1])


def poisson_box_3d(lo: np.ndarray, hi: np.ndarray, min_dist: float, n_tries: int, rng: np.random.Generator,
                   max_pts: int = 15000) -> np.ndarray:
    """Fast 3D dart-throwing in [lo, hi] matching Table 1 (~14,500 points for s=20 m when min_dist=0.68 m)."""
    cell = min_dist / np.sqrt(3.0)
    r2 = min_dist * min_dist
    pts: list[np.ndarray] = []
    grid: dict[tuple[int, int, int], list[int]] = {}
    cand = rng.uniform(lo, hi, size=(n_tries, 3))
    for p in cand:
        gx = int(np.floor((p[0] - lo[0]) / cell))
        gy = int(np.floor((p[1] - lo[1]) / cell))
        gz = int(np.floor((p[2] - lo[2]) / cell))
        hit = False
        for dx in (-2, -1, 0, 1, 2):
            if hit:
                break
            for dy in (-2, -1, 0, 1, 2):
                if hit:
                    break
                for dz in (-2, -1, 0, 1, 2):
                    idxs = grid.get((gx + dx, gy + dy, gz + dz))
                    if not idxs:
                        continue
                    for idx in idxs:
                        d = p - pts[idx]
                        if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < r2:
                            hit = True
                            break
                    if hit:
                        break
        if not hit:
            idx = len(pts)
            pts.append(p)
            grid.setdefault((gx, gy, gz), []).append(idx)
            if len(pts) >= max_pts:
                break
    return np.asarray(pts, dtype=np.float64)


def _jitter_dirs(base_dirs: np.ndarray, count: int, deg_std: float, rng: np.random.Generator) -> np.ndarray:
    idx = rng.integers(0, len(base_dirs), size=count)
    d = base_dirs[idx].copy()
    if deg_std > 0.0:
        d += rng.normal(0.0, np.radians(deg_std), size=d.shape)
    d /= np.maximum(np.linalg.norm(d, axis=1, keepdims=True), 1e-12)
    return d


def generate_fracture_discs(archetype: str, box_half: float, rng: np.random.Generator) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Generate 3D fracture discs matching Paper Table 1 (#D = 15..44 for s = 20 m)."""
    s = 2.0 * box_half
    scale = s / 20.0
    lo = np.full(3, -box_half)
    hi = np.full(3, box_half)
    in_lo = np.full(3, -box_half + 3.0 * scale)
    in_hi = np.full(3, box_half - 3.0 * scale)

    if archetype == "equidimensional":
        # Paper Table 1: #D ~ 15..20
        centers = poisson_box_3d(in_lo, in_hi, 6.2 * scale, 800, rng, max_pts=20)
        axes = np.array([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
        normals = _jitter_dirs(axes, len(centers), deg_std=3.0, rng=rng)
        radii = rng.uniform(10.0 * scale, 15.0 * scale, size=len(centers))
    elif archetype == "rhombohedral":
        # Paper Table 1: #D ~ 24
        centers = poisson_box_3d(in_lo, in_hi, 5.4 * scale, 900, rng, max_pts=26)
        s2 = 1.0 / np.sqrt(2.0)
        axes = np.array([[s2, s2, 0.0], [0.0, s2, s2], [s2, 0.0, s2], [-s2, s2, 0.0]])
        normals = _jitter_dirs(axes, len(centers), deg_std=3.0, rng=rng)
        radii = rng.uniform(10.0 * scale, 15.0 * scale, size=len(centers))
    elif archetype == "polyhedral":
        # Paper Table 1: #D = 44, random orientations on S^2, radii ~ 3..10 m
        centers = poisson_box_3d(lo * 0.85, hi * 0.85, 4.6 * scale, 1200, rng, max_pts=44)
        normals = rng.normal(size=(len(centers), 3))
        normals /= np.maximum(np.linalg.norm(normals, axis=1, keepdims=True), 1e-12)
        radii = rng.uniform(3.5 * scale, 10.5 * scale, size=len(centers))
    elif archetype == "tabular":
        # Paper Table 1: #D = 30 (9 persistent bedding planes + ~21 small s/10..s/5 cross-joints)
        n_beds = 10
        step = s / n_beds
        ys = -box_half + step * np.arange(1, n_beds) + rng.uniform(-0.10 * step, 0.10 * step, size=n_beds - 1)
        bed_c = np.column_stack([np.zeros_like(ys), ys, np.zeros_like(ys)])
        bed_n = _jitter_dirs(np.array([[0.0, 1.0, 0.0]]), len(ys), deg_std=2.0, rng=rng)
        bed_r = np.full(len(ys), 20.0 * scale)

        cross_c = poisson_box_3d(lo * 0.82, hi * 0.82, 5.2 * scale, 900, rng, max_pts=21)
        cross_axes = np.array([[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]])
        cross_n = _jitter_dirs(cross_axes, len(cross_c), deg_std=4.5, rng=rng)
        cross_r = rng.uniform(2.2 * scale, 4.4 * scale, size=len(cross_c))

        centers = np.vstack([bed_c, cross_c])
        normals = np.vstack([bed_n, cross_n])
        radii = np.concatenate([bed_r, cross_r])
    elif archetype == "stratified":
        # Fig. 6 / Fig. 11: Rhombohedral massive lower blocks transitioning into Tabular upper shelves
        c_rh = poisson_box_3d(np.array([-box_half * 0.78, -box_half * 0.82, -box_half * 0.78]),
                              np.array([box_half * 0.78, 0.12 * box_half, box_half * 0.78]), 5.2 * scale, 800, rng, max_pts=16)
        s2 = 1.0 / np.sqrt(2.0)
        n_rh = _jitter_dirs(np.array([[s2, s2, 0.0], [0.0, s2, s2], [s2, 0.0, s2], [-s2, s2, 0.0]]), len(c_rh), 3.0, rng)
        r_rh = rng.uniform(9.5 * scale, 14.0 * scale, size=len(c_rh))

        ys = np.linspace(0.05 * box_half, box_half * 0.86, 5) + rng.uniform(-0.15 * scale, 0.15 * scale, size=5)
        c_tb = np.column_stack([np.zeros_like(ys), ys, np.zeros_like(ys)])
        n_tb = _jitter_dirs(np.array([[0.0, 1.0, 0.0]]), len(ys), 2.0, rng)
        r_tb = np.full(len(ys), 20.0 * scale)

        c_cr = poisson_box_3d(np.array([-box_half * 0.82, 0.0, -box_half * 0.82]),
                              np.array([box_half * 0.82, box_half * 0.86, box_half * 0.82]), 5.0 * scale, 600, rng, max_pts=12)
        n_cr = _jitter_dirs(np.array([[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]), len(c_cr), 4.5, rng)
        r_cr = rng.uniform(2.4 * scale, 4.8 * scale, size=len(c_cr))

        centers = np.vstack([c_rh, c_tb, c_cr])
        normals = np.vstack([n_rh, n_tb, n_cr])
        radii = np.concatenate([r_rh, r_tb, r_cr])
    else:
        raise ValueError(f"Unknown fracture archetype: {archetype}")

    return centers, normals, radii


def segments_hit_any_disc(p0: np.ndarray, p1: np.ndarray,
                          centers: np.ndarray, normals: np.ndarray, radii2: np.ndarray) -> np.ndarray:
    if len(p0) == 0 or len(centers) == 0:
        return np.zeros(len(p0), dtype=bool)
    K = len(p0)
    out = np.zeros(K, dtype=bool)
    c_dot_n = np.sum(centers * normals, axis=1)[None, :]
    step = 8192
    for s in range(0, K, step):
        a = p0[s:s + step]
        b = p1[s:s + step]
        ab = b - a
        ha = a @ normals.T - c_dot_n
        hb = b @ normals.T - c_dot_n
        straddle = (ha * hb) <= 0.0
        denom = ab @ normals.T
        valid = straddle & (np.abs(denom) > 1e-9)
        if not valid.any():
            continue
        bi, di = np.nonzero(valid)
        t = -ha[bi, di] / denom[bi, di]
        in_seg = (t >= 0.0) & (t <= 1.0)
        if not in_seg.any():
            continue
        bi, di, t = bi[in_seg], di[in_seg], t[in_seg]
        hit_pt = a[bi] + t[:, None] * ab[bi] - centers[di]
        hit = np.einsum("ij,ij->i", hit_pt, hit_pt) <= radii2[di]
        if hit.any():
            out[s + bi[hit]] = True
    return out


def compute_block_clusters(pts: np.ndarray, centers: np.ndarray, normals: np.ndarray, radii: np.ndarray,
                           r_neigh: float, r_max_block: float, min_pts: int = 12) -> list[np.ndarray]:
    tree = cKDTree(pts)
    pairs = tree.query_pairs(r_neigh, output_type="ndarray")
    radii2 = radii * radii
    if len(pairs) > 0:
        blocked = segments_hit_any_disc(pts[pairs[:, 0]], pts[pairs[:, 1]], centers, normals, radii2)
        kept = pairs[~blocked]
    else:
        kept = np.zeros((0, 2), dtype=np.int32)

    n = len(pts)
    adj: list[list[int]] = [[] for _ in range(n)]
    for i, j in kept:
        adj[int(i)].append(int(j))
        adj[int(j)].append(int(i))

    visited = np.zeros(n, dtype=bool)
    rmax2 = r_max_block * r_max_block
    clusters: list[np.ndarray] = []

    for start in range(n):
        if visited[start]:
            continue
        queue = [start]
        q_head = 0
        cluster_idx: list[int] = []
        cluster_pts = np.empty((0, 3), dtype=np.float64)

        while q_head < len(queue):
            u = queue[q_head]
            q_head += 1
            if visited[u]:
                continue
            pu = pts[u]
            if len(cluster_pts) > 0:
                diff = cluster_pts - pu[None, :]
                if np.any(np.einsum("ij,ij->i", diff, diff) > rmax2):
                    continue
                q_rep = np.broadcast_to(pu, cluster_pts.shape)
                if np.any(segments_hit_any_disc(q_rep, cluster_pts, centers, normals, radii2)):
                    continue
            visited[u] = True
            cluster_idx.append(u)
            cluster_pts = pts[cluster_idx]
            for v in adj[u]:
                if not visited[v]:
                    queue.append(v)

        if len(cluster_idx) >= min_pts:
            clusters.append(cluster_pts)

    return clusters


def deduplicate_planes(equations: np.ndarray, cos_tol: float = 0.9994, off_tol: float = 1e-3) -> tuple[np.ndarray, np.ndarray]:
    normals: list[np.ndarray] = []
    offsets: list[float] = []
    for eq in equations:
        n = eq[:3].astype(np.float64)
        n_norm = np.linalg.norm(n)
        if n_norm < 1e-9:
            continue
        n /= n_norm
        off = float(-eq[3] / n_norm)
        dup = False
        for en, eo in zip(normals, offsets):
            if float(n @ en) > cos_tol and abs(off - eo) < off_tol:
                dup = True
                break
        if not dup:
            normals.append(n)
            offsets.append(off)
    return np.asarray(normals, dtype=np.float64), np.asarray(offsets, dtype=np.float64)


def build_implicit_blocks(clusters: list[np.ndarray], rng: np.random.Generator,
                          scale: float = 1.0, smooth_frac: float = 0.18,
                          smooth_min: float = 0.05, smooth_max: float = 0.25) -> list[ImplicitBlock]:
    blocks: list[ImplicitBlock] = []
    max_inflate = 0.85 * scale
    for pts in clusters:
        if len(pts) < 5:
            continue
        try:
            hull = ConvexHull(pts)
        except Exception:
            continue
        normals, offsets = deduplicate_planes(hull.equations)
        if len(normals) < 4:
            continue
        hull_verts = pts[hull.vertices]
        center = hull_verts.mean(axis=0)
        d_center = center @ normals.T - offsets
        if np.any(d_center >= -1e-4):
            center = pts.mean(axis=0)
            d_center = center @ normals.T - offsets
            if np.any(d_center >= -1e-4):
                continue
        inscribed_r = float(np.min(-d_center))
        sr = float(np.clip(smooth_frac * inscribed_r, smooth_min, smooth_max))
        pad = sr + max_inflate + 0.25 * scale
        lo = hull_verts.min(axis=0) - pad
        hi = hull_verts.max(axis=0) + pad
        blocks.append(ImplicitBlock(
            normals=normals.astype(np.float32),
            offsets=offsets.astype(np.float32),
            smooth_r=sr,
            bbox_lo=lo.astype(np.float32),
            bbox_hi=hi.astype(np.float32),
            center=center.astype(np.float32),
            inscribed_r=inscribed_r,
            phase_shift=rng.uniform(0.0, 1.0, size=3).astype(np.float32),
        ))
    return blocks


def generate_block_tile(archetype: str, seed: int = 1234, tile_size: float = 20.0,
                        n_poisson_tries: int = 14000) -> list[ImplicitBlock]:
    """Full Paris 2020 Sec. 4 pipeline tuned to match aparis69/Rock-fracturing's exact inter-block crevice width:
    min_dist = 0.90 * scale (~5,200 pts) leaves crisp recessed clefts between hulls that contrasty [0..0.58] outward
    gradient warp bridges at ridges while preserving deep overhanging shadow fissures in valleys.
    """
    rng = np.random.default_rng(seed)
    scale = tile_size / 20.0
    half = 0.5 * tile_size
    lo, hi = np.full(3, -half), np.full(3, half)
    pts = poisson_box_3d(lo, hi, min_dist=0.90 * scale, n_tries=n_poisson_tries, rng=rng, max_pts=6200)
    centers, normals, radii = generate_fracture_discs(archetype, half, rng)
    clusters = compute_block_clusters(
        pts, centers, normals, radii,
        r_neigh=2.45 * scale,
        r_max_block=10.5 * scale,
        min_pts=10,
    )
    return build_implicit_blocks(
        clusters, rng,
        scale=scale,
        smooth_frac=0.14,
        smooth_min=0.032 * scale,
        smooth_max=0.20 * scale,
    )


def smax_val_and_grad(d1: np.ndarray, g1: np.ndarray,
                      d2: np.ndarray, g2: np.ndarray, sr: float) -> tuple[np.ndarray, np.ndarray]:
    diff = d1 - d2
    u = np.clip(diff / sr, -1.0, 1.0)
    h = 1.0 - np.abs(u)
    val = np.maximum(d1, d2) + (0.25 * sr) * (h * h)
    w1 = 0.5 * (1.0 + u)
    grad = w1[:, None] * g1 + (1.0 - w1)[:, None] * g2
    return val, grad


def block_val_and_grad(blk: ImplicitBlock, P: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Evaluate smooth convex block SDF b_i(P) and exact outward gradient +grad b_i(P)."""
    d_all = P @ blk.normals.T - blk.offsets[None, :]
    sr = blk.smooth_r
    N_pts = len(P)
    d = d_all[:, 0].copy()
    g = np.broadcast_to(blk.normals[0], (N_pts, 3)).copy()
    for m in range(1, len(blk.normals)):
        nm = np.broadcast_to(blk.normals[m], (N_pts, 3))
        d, g = smax_val_and_grad(d, g, d_all[:, m], nm, sr)
    return d, g


def block_val_only(blk: ImplicitBlock, P: np.ndarray) -> np.ndarray:
    d_all = P @ blk.normals.T - blk.offsets[None, :]
    sr = blk.smooth_r
    d = d_all[:, 0].copy()
    for m in range(1, len(blk.normals)):
        dm = d_all[:, m]
        h = np.maximum(1.0 - np.abs(d - dm) / sr, 0.0)
        d = np.maximum(d, dm) + (0.25 * sr) * (h * h)
    return d


def triplanar_relief(P: np.ndarray, n_unit: np.ndarray, phase: np.ndarray,
                     bed_map: np.ndarray, steep_map: np.ndarray, tex_scale: float) -> np.ndarray:
    q = P * tex_scale + phase[None, :]
    wx = np.abs(n_unit[:, 0])
    wy = np.abs(n_unit[:, 1])
    wz = np.abs(n_unit[:, 2])
    wsum = np.maximum(wx + wy + wz, 1e-8)
    wx /= wsum; wy /= wsum; wz /= wsum
    rx = bilinear_periodic(steep_map, q[:, 2], q[:, 1])
    ry = bilinear_periodic(bed_map, q[:, 0], q[:, 2])
    rz = bilinear_periodic(steep_map, q[:, 0], q[:, 1])
    return wx * rx + wy * ry + wz * rz


def eval_warped_block_set(blocks: list[ImplicitBlock], P: np.ndarray,
                          bed_map: np.ndarray, steep_map: np.ndarray,
                          warp_strength: float = 0.65, base_inflate: float = 0.12,
                          tex_scale: float = 0.1642) -> np.ndarray:
    """Evaluate min_i b_i(p - grad(b_i)(p) * s_i(p)) over all blocks overlapping P.
    Note minus sign on outward grad(b_i): matches blocks.cpp:35+185 outward block inflation so adjacent
    blocks interlock across fracture discs with tight V-crevices instead of floating air gaps!
    """
    best = np.full(len(P), 1e6, dtype=np.float32)
    max_reach = base_inflate + warp_strength + 0.15
    for blk in blocks:
        mask = (
            (P[:, 0] >= blk.bbox_lo[0]) & (P[:, 0] <= blk.bbox_hi[0]) &
            (P[:, 1] >= blk.bbox_lo[1]) & (P[:, 1] <= blk.bbox_hi[1]) &
            (P[:, 2] >= blk.bbox_lo[2]) & (P[:, 2] <= blk.bbox_hi[2])
        )
        if not np.any(mask):
            continue
        idx = np.nonzero(mask)[0]
        Pm = P[idx]
        d0, g0 = block_val_and_grad(blk, Pm)
        near = d0 < (best[idx] + max_reach)
        if not np.any(near):
            continue
        idx2 = idx[near]
        Pn = Pm[near]
        gn = g0[near]  # outward gradient
        gn_len = np.maximum(np.linalg.norm(gn, axis=1, keepdims=True), 1e-8)
        n_unit = gn / gn_len
        s = base_inflate + warp_strength * triplanar_relief(Pn, n_unit, blk.phase_shift, bed_map, steep_map, tex_scale)
        # Step INWARD along the NORMALIZED gradient (-n_unit) per Paris 2020 Eq. (3) so convex edges never pinch!
        Pw = Pn - n_unit * s[:, None]
        dw = block_val_only(blk, Pw).astype(np.float32)
        best[idx2] = np.minimum(best[idx2], dw)
    return best
