#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""High-to-low procedural fractured rock swatch generator & analytical SDF baker.

Pipeline per swatch archetype:
  1. Generate Paris 2020 implicit convex-hull blocks (scaled to theater room scale, blocks ~0.35..1.3 m)
     and selectively amplify a 4.6 m x 3.5 m theater side-wall + vault overhang patch (Paris Sec. 5),
     backed by solid host rock so deep inter-block crevices never open holes to the exterior.
  2. Extract meso-scale isosurface via Marching Cubes (h = 2.0 cm), weld & QEM-decimate to VR budget
     (~14k tris per 4.6 m wall patch -> ~100k tris full theater), unwrap UV1 via xatlas, and build
     orthonormal per-vertex tangents.
  3. High-to-Low Analytical Implicit Bake on UV1 (1024x1024) with 6-px seam dilation:
     - Newton-project each UV1 texel onto the exact un-decimated high-detail implicit surface F_hi(p*)=0
       (includes multi-scale fractographic cleavage steps + directional hackle striae).
     - Evaluate 4-tap tetrahedral normal n_hi(p*) at eps = 1.5 mm -> tangent-space normal map.
     - Evaluate 5-tap volumetric SDF ambient occlusion across inter-block fissures -> ORM.r.
     - Evaluate 3D SDF curvature (convex arêtes vs concave clefts) -> ORM.b and roughness modulation -> ORM.g.
     - Synthesize stratified dark bedrock albedo tinted by block mineral ID, cavity, and fracture freshness.
"""
import argparse, json, sys, time
from pathlib import Path
import numpy as np
from scipy import ndimage
from skimage.measure import marching_cubes
import fast_simplification as fs
import xatlas
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import paris_blocks as pb


# Swatch wall geometry in Prim theater coordinates:
# Theater spans X in [-4, 4], Y in [0, 3.6], Z in [-6, 6]; screen is at Z = -5.95.
# Swatch occupies the left amphitheater wall X ~ -3.55..-2.2, Y in [0, 3.55], Z in [-2.5, +2.3].
SWATCH_BOUNDS_LO = np.array([-4.15, -0.04, -2.55], dtype=np.float32)
SWATCH_BOUNDS_HI = np.array([-2.15,  3.62,  2.35], dtype=np.float32)


def host_wall_sdf(P: np.ndarray) -> np.ndarray:
    """Coarse theater side-wall + upper vault curve SDF: negative inside solid rock, positive inside room."""
    x, y, z = P[:, 0], P[:, 1], P[:, 2]
    # Base wall at x = -3.45, curving inward above y = 2.15 to form an amphitheater vault overhang
    vault_in = 0.68 * np.clip((y - 2.05) / 1.55, 0.0, 1.0) ** 1.85
    # Gentle amphitheater plan bow along z
    plan_bow = 0.14 * np.cos(0.55 * z)
    wall_x = -3.48 + vault_in + plan_bow
    return x - wall_x


class AmplifiedRockField:
    """Evaluates both meso-scale (for meshing) and micro-fractographic (for high-to-low normal/AO/curv baking)
    implicit fields over a set of selectively replicated Paris 2020 blocks + solid host backing.
    """

    def __init__(self, archetype: str, seed: int = 2026):
        self.archetype = archetype
        self.seed = seed
        self.bed_map, self.steep_map = pb.make_meso_warp_maps(seed=seed + 17, res=256)
        self.fine_bed, self.fine_steep = pb.make_fractographic_relief(seed=seed + 91, res=512)

        # Two staggered Paris block tiles (foreground + recessed backing tier) so 100% of the 4.8 m x 3.6 m wall
        # is solid interlocking fractured bedrock with deep shadowed crevices and ZERO bare smooth backing windows!
        tile_s = 3.0
        raw_fg = pb.generate_block_tile(archetype, seed=seed, tile_size=tile_s)
        raw_bg = pb.generate_block_tile(archetype, seed=seed + 777, tile_size=tile_s * 1.15)

        placed: list[pb.ImplicitBlock] = []
        rng = np.random.default_rng(seed + 303)
        wall_center = np.array([-3.35, 1.80, -0.10], dtype=np.float32)

        tiers = [
            (raw_fg, tile_s, wall_center, -0.36, 0.14, 0.005, 0.017),
            (raw_bg, tile_s * 1.15, wall_center + np.array([-0.26, 0.73, 0.91], dtype=np.float32), -0.68, -0.06, 0.006, 0.020),
        ]
        for raw_blocks, ts, ctr, hf_lo, hf_hi, sr_lo, sr_hi in tiers:
            for x_shift in (-ts, 0.0, ts):
                for y_shift in (-ts, 0.0, ts):
                    for z_shift in (-ts, 0.0, ts):
                        offset = ctr + np.array([x_shift, y_shift, z_shift], dtype=np.float32)
                        for blk in raw_blocks:
                            c_w = blk.center + offset
                            if (c_w[1] < -0.55 or c_w[1] > 4.15 or c_w[2] < -3.10 or c_w[2] > 2.90 or
                                    c_w[0] < -4.55 or c_w[0] > -2.05):
                                continue
                            hf = float(host_wall_sdf(c_w[None, :])[0])
                            if hf < hf_lo or hf > hf_hi:
                                continue
                            off_w = blk.offsets + (blk.normals @ offset)
                            sr_w = float(np.clip(blk.smooth_r * 0.45, sr_lo, sr_hi))
                            pad = sr_w + 0.16
                            placed.append(pb.ImplicitBlock(
                                normals=blk.normals,
                                offsets=off_w.astype(np.float32),
                                smooth_r=sr_w,
                                bbox_lo=(blk.bbox_lo - blk.center + c_w - pad).astype(np.float32),
                                bbox_hi=(blk.bbox_hi - blk.center + c_w + pad).astype(np.float32),
                                center=c_w,
                                inscribed_r=blk.inscribed_r,
                                phase_shift=rng.uniform(0.0, 1.0, size=3).astype(np.float32),
                            ))
        self.blocks = placed
        # Prepack block AABBs for fast spatial culling
        self.b_lo = np.array([b.bbox_lo for b in placed], dtype=np.float32)
        self.b_hi = np.array([b.bbox_hi for b in placed], dtype=np.float32)
        # Per-block subtle mineral albedo tone factor
        self.b_tone = rng.uniform(0.84, 1.18, size=len(placed)).astype(np.float32)

    def eval(self, P: np.ndarray, high_detail: bool = True, return_block_id: bool = False):
        """Evaluate amplified wall SDF at P: (N, 3) float32.
        Meso warp (~7 cm) shapes geometry; high_detail adds crisp fractographic steps & hackle (~4..18 mm) for baking.
        """
        P = np.asarray(P, dtype=np.float32)
        h_base = host_wall_sdf(P)
        # Deep fallback wall 0.42 m behind host surface (completely hidden behind the 2-tier block pack)
        d_back = h_base + 0.42
        best = d_back.copy()
        best_id = np.full(len(P), -1, dtype=np.int32)

        # Keep warp strictly band-limited & moderate so planar fracture faces stay recognizably planar with crisp stepped facets!
        warp_macro = 0.082
        base_inf = 0.018
        tex_scale_macro = 0.72  # ~1.4 m period on k=1..14 meso map -> wavelengths >= 10 cm
        warp_micro = 0.0045 if high_detail else 0.0
        tex_scale_micro = 0.95  # Nyquist-safe (>= 2.5 cm wavelengths) secondary cleavage steps for UV1 normal bake

        for bi, blk in enumerate(self.blocks):
            lo, hi = self.b_lo[bi], self.b_hi[bi]
            mask = (
                (P[:, 0] >= lo[0]) & (P[:, 0] <= hi[0]) &
                (P[:, 1] >= lo[1]) & (P[:, 1] <= hi[1]) &
                (P[:, 2] >= lo[2]) & (P[:, 2] <= hi[2])
            )
            if not np.any(mask):
                continue
            idx = np.nonzero(mask)[0]
            Pm = P[idx]
            d0, g0 = pb.block_val_and_grad(blk, Pm)
            near = d0 < (best[idx] + base_inf + warp_macro + warp_micro + 0.06)
            if not np.any(near):
                continue
            idx2 = idx[near]
            Pn = Pm[near]
            gn = g0[near]
            gn_len = np.maximum(np.linalg.norm(gn, axis=1, keepdims=True), 1e-8)
            n_unit = gn / gn_len

            r_mac = pb.triplanar_relief(Pn, n_unit, blk.phase_shift, self.bed_map, self.steep_map, tex_scale_macro)
            s = base_inf + warp_macro * r_mac
            if high_detail:
                r_mic = pb.triplanar_relief(Pn, n_unit, blk.phase_shift * 2.3 + 0.19, self.fine_bed, self.fine_steep, tex_scale_micro) - 0.5
                s = s + warp_micro * r_mic

            # Step INWARD along NORMALIZED gradient (-n_unit) per Paris 2020 Eq. (3) so convex edges never pinch!
            Pw = Pn - n_unit * s[:, None]
            dw = pb.block_val_only(blk, Pw).astype(np.float32)
            improved = dw < best[idx2]
            if np.any(improved):
                upd = idx2[improved]
                best[upd] = dw[improved]
                if return_block_id:
                    best_id[upd] = bi

        if return_block_id:
            return best, best_id
        return best

    def grad_hi(self, P: np.ndarray, eps: float = 0.0018) -> np.ndarray:
        """4-tap tetrahedral numerical gradient of F_hi(P) at millimeter scale (Inigo Quilez stencil)."""
        k = float(eps / np.sqrt(3.0))
        e0 = np.array([ k, -k, -k], dtype=np.float32)
        e1 = np.array([-k, -k,  k], dtype=np.float32)
        e2 = np.array([-k,  k, -k], dtype=np.float32)
        e3 = np.array([ k,  k,  k], dtype=np.float32)
        f0 = self.eval(P + e0, high_detail=True)
        f1 = self.eval(P + e1, high_detail=True)
        f2 = self.eval(P + e2, high_detail=True)
        f3 = self.eval(P + e3, high_detail=True)
        g = (f0[:, None] * e0 + f1[:, None] * e1 + f2[:, None] * e2 + f3[:, None] * e3) * (0.75 / (k * k))
        # Note: sum e_i e_i^T = 4 k^2 I, so grad = sum(f_i e_i) / (4 k^2)
        g = (f0[:, None] * e0 + f1[:, None] * e1 + f2[:, None] * e2 + f3[:, None] * e3) / (4.0 * k * k)
        return g


def weld_and_clean(V: np.ndarray, F: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    key = np.round(V * 1e5).astype(np.int64)
    _, first, inv = np.unique(key, axis=0, return_index=True, return_inverse=True)
    V2 = V[first]
    F2 = inv[F]
    ok = (F2[:, 0] != F2[:, 1]) & (F2[:, 1] != F2[:, 2]) & (F2[:, 0] != F2[:, 2])
    F2 = F2[ok]
    tri = V2[F2]
    area2 = np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)
    F2 = F2[area2 > 1e-10]
    used, inv2 = np.unique(F2.ravel(), return_inverse=True)
    return V2[used], inv2.reshape(-1, 3)


def extract_lowpoly_wall(field: AmplifiedRockField, h: float = 0.020, target_tris: int = 14500) -> dict:
    """Sample meso SDF at h=2cm, extract room-facing surface, QEM decimate, xatlas UV1 unwrap, compute tangents."""
    t0 = time.time()
    lo, hi = SWATCH_BOUNDS_LO, SWATCH_BOUNDS_HI
    nx = int(np.ceil((hi[0] - lo[0]) / h)) + 1
    ny = int(np.ceil((hi[1] - lo[1]) / h)) + 1
    nz = int(np.ceil((hi[2] - lo[2]) / h)) + 1
    xs = np.linspace(lo[0], hi[0], nx, dtype=np.float32)
    ys = np.linspace(lo[1], hi[1], ny, dtype=np.float32)
    zs = np.linspace(lo[2], hi[2], nz, dtype=np.float32)

    vol = np.empty((nx, ny, nz), dtype=np.float32)
    # Evaluate in Z slabs to stay friendly on memory
    slab = 24
    for z0 in range(0, nz, slab):
        z1 = min(z0 + slab, nz)
        X, Y, Z = np.meshgrid(xs, ys, zs[z0:z1], indexing="ij")
        P = np.column_stack([X.ravel(), Y.ravel(), Z.ravel()])
        vol[:, :, z0:z1] = field.eval(P, high_detail=False).reshape(nx, ny, z1 - z0)

    sp = (float(xs[1] - xs[0]), float(ys[1] - ys[0]), float(zs[1] - zs[0]))
    V, F, _, _ = marching_cubes(vol, level=0.0, spacing=sp)
    V = V.astype(np.float32) + lo[None, :]
    F = F.astype(np.int32)

    # Orient faces outward into the room (+X/+gradient direction)
    tri = V[F]
    fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    cent = tri.mean(axis=1)
    sub = slice(None, None, max(1, len(cent) // 1500))
    gh = field.grad_hi(cent[sub], eps=0.015)
    if float(np.mean(np.sum(fn[sub] * gh, axis=1))) < 0.0:
        F = F[:, [0, 2, 1]]

    # Trim boundary box cap faces (keep interior room-facing rock within margin of box faces)
    cent = V[F].mean(axis=1)
    keep = (
        (cent[:, 0] > lo[0] + 0.08) &
        (cent[:, 1] > 0.0) & (cent[:, 1] < hi[1] - 0.05) &
        (cent[:, 2] > lo[2] + 0.06) & (cent[:, 2] < hi[2] - 0.06)
    )
    F = F[keep]
    # Snap floor contact vertices tightly to y=0
    V[np.abs(V[:, 1]) < 0.012, 1] = 0.0
    V, F = weld_and_clean(V, F)
    raw_tris = len(F)

    # Multi-pass QEM decimation to VR target budget
    v_s, f_s = V.astype(np.float32), F.astype(np.uint32)
    for _ in range(6):
        if len(f_s) <= target_tris:
            break
        red = min(0.85, 1.0 - target_tris / len(f_s))
        v_s, f_s = fs.simplify(v_s, f_s, target_reduction=red, agg=7)
        v_s, f_s = v_s.astype(np.float32), f_s.astype(np.uint32)
    V_lo, F_lo = weld_and_clean(v_s.astype(np.float32), f_s.astype(np.int32))

    # Smooth area-weighted vertex normals (continuous across faces so baked normal map carries crisp bevels/steps seamlessly!)
    tri = V_lo[F_lo]
    fn_raw = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    vn = np.zeros_like(V_lo)
    for c in range(3):
        np.add.at(vn, F_lo[:, c], fn_raw)
    vn /= np.maximum(np.linalg.norm(vn, axis=1, keepdims=True), 1e-12)

    # xatlas UV1 parameterization
    vmapping, indices, uvs = xatlas.parametrize(V_lo, F_lo.astype(np.uint32))
    pos = V_lo[vmapping].astype(np.float32)
    nrm = vn[vmapping].astype(np.float32)
    uv = uvs.astype(np.float32)
    idx = indices.astype(np.int32)

    # Compute Lengyel / glTF tangent frame aligned with UV1
    tan = compute_tangents(pos, nrm, uv, idx)
    print(f"  [{field.archetype}] low-poly wall: {raw_tris} -> {len(idx)} tris, {len(pos)} uv-verts ({time.time() - t0:.1f}s)")
    return dict(pos=pos, nrm=nrm, uv=uv, tan=tan, idx=idx, blocks=len(field.blocks), raw_tris=raw_tris,
                vol=vol, vol_lo=lo.copy(), vol_sp=np.array(sp, dtype=np.float32))


def compute_tangents(pos: np.ndarray, nrm: np.ndarray, uv: np.ndarray, idx: np.ndarray) -> np.ndarray:
    """Standard Lengyel tangent/bitangent accumulation matching glTF 2.0: B = w * cross(N, T)."""
    n_v = len(pos)
    tan1 = np.zeros((n_v, 3), dtype=np.float64)
    tan2 = np.zeros((n_v, 3), dtype=np.float64)

    p0, p1, p2 = pos[idx[:, 0]], pos[idx[:, 1]], pos[idx[:, 2]]
    w0, w1, w2 = uv[idx[:, 0]], uv[idx[:, 1]], uv[idx[:, 2]]
    dp1 = (p1 - p0).astype(np.float64)
    dp2 = (p2 - p0).astype(np.float64)
    du1 = (w1[:, 0] - w0[:, 0]).astype(np.float64)
    dv1 = (w1[:, 1] - w0[:, 1]).astype(np.float64)
    du2 = (w2[:, 0] - w0[:, 0]).astype(np.float64)
    dv2 = (w2[:, 1] - w0[:, 1]).astype(np.float64)

    det = du1 * dv2 - du2 * dv1
    valid = np.abs(det) > 1e-10
    r = np.zeros_like(det)
    r[valid] = 1.0 / det[valid]
    sdir = (dv2[:, None] * dp1 - dv1[:, None] * dp2) * r[:, None]
    tdir = (du1[:, None] * dp2 - du2[:, None] * dp1) * r[:, None]

    for c in range(3):
        np.add.at(tan1, idx[:, c], sdir)
        np.add.at(tan2, idx[:, c], tdir)

    N = nrm.astype(np.float64)
    # Gram-Schmidt orthogonalize T against N
    T = tan1 - N * np.sum(N * tan1, axis=1, keepdims=True)
    t_len = np.linalg.norm(T, axis=1, keepdims=True)
    deg = t_len[:, 0] < 1e-8
    if np.any(deg):
        up = np.where(np.abs(N[deg, 1:2]) < 0.9, np.array([[0.0, 1.0, 0.0]]), np.array([[1.0, 0.0, 0.0]]))
        T[deg] = np.cross(up, N[deg])
        t_len[deg] = np.linalg.norm(T[deg], axis=1, keepdims=True)
    T /= np.maximum(t_len, 1e-12)

    # Handedness w: sign of dot(cross(N, T), tan2). Note in glTF UV (v=0 top of image), v increases downward;
    # keeping B = w * cross(N, T) consistent between baker and glTF reader guarantees exact normal reconstruction!
    handed = np.where(np.sum(np.cross(N, T) * tan2, axis=1) < 0.0, -1.0, 1.0)
    return np.column_stack([T, handed]).astype(np.float32)


def rasterize_uv_attributes(pos: np.ndarray, nrm: np.ndarray, tan: np.ndarray, uv: np.ndarray, idx: np.ndarray,
                            res: int = 1024) -> dict:
    """Rasterize interpolated world pos, smooth normal, and tangent into UV1 space (res x res).
    Uses conservative pixel-center + triangle-edge coverage so thin charts never miss pixels.
    """
    mask = np.zeros((res, res), dtype=bool)
    p_map = np.zeros((res, res, 3), dtype=np.float32)
    n_map = np.zeros((res, res, 3), dtype=np.float32)
    t_map = np.zeros((res, res, 4), dtype=np.float32)

    # In glTF, UV (0,0) is upper-left pixel (row=0, col=0): col = u * res, row = v * res
    px = uv[idx, 0] * res
    py = uv[idx, 1] * res

    x0, x1, x2 = px[:, 0], px[:, 1], px[:, 2]
    y0, y1, y2 = py[:, 0], py[:, 1], py[:, 2]
    area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)

    xmin = np.clip(np.floor(px.min(axis=1) - 0.5).astype(np.int32), 0, res - 1)
    xmax = np.clip(np.ceil(px.max(axis=1) + 0.5).astype(np.int32), 0, res - 1)
    ymin = np.clip(np.floor(py.min(axis=1) - 0.5).astype(np.int32), 0, res - 1)
    ymax = np.clip(np.ceil(py.max(axis=1) + 0.5).astype(np.int32), 0, res - 1)

    for ti in range(len(idx)):
        a = area[ti]
        if abs(a) < 1e-6:
            continue
        xlo, xhi, ylo, yhi = xmin[ti], xmax[ti], ymin[ti], ymax[ti]
        gx = np.arange(xlo, xhi + 1, dtype=np.float32) + 0.5
        gy = np.arange(ylo, yhi + 1, dtype=np.float32) + 0.5
        XX, YY = np.meshgrid(gx, gy, indexing="xy")
        inv_a = 1.0 / a
        w0 = ((x1[ti] - XX) * (y2[ti] - YY) - (x2[ti] - XX) * (y1[ti] - YY)) * inv_a
        w1 = ((x2[ti] - XX) * (y0[ti] - YY) - (x0[ti] - XX) * (y2[ti] - YY)) * inv_a
        w2 = 1.0 - w0 - w1
        # Conservative slack for chart boundary texels
        inside = (w0 >= -0.04) & (w1 >= -0.04) & (w2 >= -0.04)
        # Prefer strict interior over slack boundary if pixel already written
        strict = (w0 >= -1e-4) & (w1 >= -1e-4) & (w2 >= -1e-4)
        cur_m = mask[ylo:yhi + 1, xlo:xhi + 1]
        write = strict | (inside & (~cur_m))
        if not np.any(write):
            continue
        wc0 = np.clip(w0[write], 0.0, 1.0)
        wc1 = np.clip(w1[write], 0.0, 1.0)
        wc2 = np.clip(w2[write], 0.0, 1.0)
        ws = np.maximum(wc0 + wc1 + wc2, 1e-8)
        wc0, wc1, wc2 = wc0 / ws, wc1 / ws, wc2 / ws

        i0, i1, i2 = idx[ti]
        p_interp = wc0[:, None] * pos[i0] + wc1[:, None] * pos[i1] + wc2[:, None] * pos[i2]
        n_interp = wc0[:, None] * nrm[i0] + wc1[:, None] * nrm[i1] + wc2[:, None] * nrm[i2]
        n_interp /= np.maximum(np.linalg.norm(n_interp, axis=1, keepdims=True), 1e-12)
        t_interp = wc0[:, None] * tan[i0] + wc1[:, None] * tan[i1] + wc2[:, None] * tan[i2]
        t_xyz = t_interp[:, :3] - n_interp * np.sum(n_interp * t_interp[:, :3], axis=1, keepdims=True)
        t_xyz /= np.maximum(np.linalg.norm(t_xyz, axis=1, keepdims=True), 1e-12)
        t_full = np.column_stack([t_xyz, np.where(t_interp[:, 3] < 0.0, -1.0, 1.0)])

        cur_m[write] = True
        p_map[ylo:yhi + 1, xlo:xhi + 1][write] = p_interp
        n_map[ylo:yhi + 1, xlo:xhi + 1][write] = n_interp
        t_map[ylo:yhi + 1, xlo:xhi + 1][write] = t_full

    return dict(mask=mask, pos=p_map, nrm=n_map, tan=t_map)


def dilate_uv_image(arr: np.ndarray, mask: np.ndarray, radius_px: int = 8) -> np.ndarray:
    """Nearest-valid-texel dilation via EDT indices so mipmaps never bleed seam backgrounds."""
    dist, indices = ndimage.distance_transform_edt(~mask, return_indices=True)
    out = arr.copy()
    fill = (~mask) & (dist <= radius_px)
    if arr.ndim == 2:
        out[fill] = arr[indices[0][fill], indices[1][fill]]
    else:
        out[fill] = arr[indices[0][fill], indices[1][fill], :]
    return out


def _build_surface_block_index(field: AmplifiedRockField, P0: np.ndarray, pad: float = 0.055) -> list[np.ndarray]:
    """Pre-filter per-block active surface texel indices once."""
    reach = 0.018 + 0.082 + 0.005 + pad
    active: list[np.ndarray] = []
    for bi, blk in enumerate(field.blocks):
        lo, hi = field.b_lo[bi] - pad, field.b_hi[bi] + pad
        mask = (
            (P0[:, 0] >= lo[0]) & (P0[:, 0] <= hi[0]) &
            (P0[:, 1] >= lo[1]) & (P0[:, 1] <= hi[1]) &
            (P0[:, 2] >= lo[2]) & (P0[:, 2] <= hi[2])
        )
        if not np.any(mask):
            active.append(np.empty(0, dtype=np.int32))
            continue
        idx = np.nonzero(mask)[0]
        d0 = pb.block_val_only(blk, P0[idx])
        active.append(idx[d0 < reach].astype(np.int32))
    return active


def _eval_indexed(field: AmplifiedRockField, P: np.ndarray, active: list[np.ndarray], return_block_id: bool = False):
    """Fast high-detail field evaluation using pre-filtered texel indices per block."""
    h_base = host_wall_sdf(P)
    best = (h_base + 0.42).astype(np.float32)
    best_id = np.full(len(P), -1, dtype=np.int32) if return_block_id else None
    warp_macro, base_inf, tex_scale_macro = 0.082, 0.018, 0.72
    warp_micro, tex_scale_micro = 0.0045, 0.95

    for bi, idx in enumerate(active):
        if len(idx) == 0:
            continue
        blk = field.blocks[bi]
        Pn = P[idx]
        _, gn = pb.block_val_and_grad(blk, Pn)
        gn_len = np.maximum(np.linalg.norm(gn, axis=1, keepdims=True), 1e-8)
        n_unit = gn / gn_len
        r_mac = pb.triplanar_relief(Pn, n_unit, blk.phase_shift, field.bed_map, field.steep_map, tex_scale_macro)
        r_mic = pb.triplanar_relief(Pn, n_unit, blk.phase_shift * 2.3 + 0.19, field.fine_bed, field.fine_steep, tex_scale_micro) - 0.5
        s = base_inf + warp_macro * r_mac + warp_micro * r_mic
        dw = pb.block_val_only(blk, Pn - n_unit * s[:, None]).astype(np.float32)
        imp = dw < best[idx]
        if np.any(imp):
            upd = idx[imp]
            best[upd] = dw[imp]
            if return_block_id:
                best_id[upd] = bi
    return (best, best_id) if return_block_id else best


def _grad_indexed(field: AmplifiedRockField, P: np.ndarray, active: list[np.ndarray], eps: float = 0.0018) -> np.ndarray:
    k = float(eps / np.sqrt(3.0))
    e0 = np.array([ k, -k, -k], dtype=np.float32)
    e1 = np.array([-k, -k,  k], dtype=np.float32)
    e2 = np.array([-k,  k, -k], dtype=np.float32)
    e3 = np.array([ k,  k,  k], dtype=np.float32)
    f0 = _eval_indexed(field, P + e0, active)
    f1 = _eval_indexed(field, P + e1, active)
    f2 = _eval_indexed(field, P + e2, active)
    f3 = _eval_indexed(field, P + e3, active)
    return (f0[:, None] * e0 + f1[:, None] * e1 + f2[:, None] * e2 + f3[:, None] * e3) / (4.0 * k * k)


def bake_high_to_low_maps(field: AmplifiedRockField, mesh_data: dict, res: int = 1024) -> dict:
    """Analytical Implicit High-to-Low Bake (accelerated via per-block surface candidate lists + trilinear SDF AO)."""
    t0 = time.time()
    rast = rasterize_uv_attributes(mesh_data["pos"], mesh_data["nrm"], mesh_data["tan"], mesh_data["uv"], mesh_data["idx"], res=res)
    mask = rast["mask"]
    ys, xs = np.nonzero(mask)
    P0 = rast["pos"][ys, xs].copy()
    N_lo = rast["nrm"][ys, xs]
    T_lo = rast["tan"][ys, xs, :3]
    W_lo = rast["tan"][ys, xs, 3:4]
    B_v = W_lo * np.cross(N_lo, T_lo)

    active = _build_surface_block_index(field, P0, pad=0.065)

    # 1. Newton-project P0 onto exact F_hi(P*) = 0 (3 iterations, clamped to +-3.8 cm)
    P = P0.copy()
    for _ in range(3):
        fv = _eval_indexed(field, P, active)
        gv = _grad_indexed(field, P, active, eps=0.0025)
        gn = np.maximum(np.linalg.norm(gv, axis=1), 1e-6)
        step = np.clip(fv / gn, -0.022, 0.022)
        P = P - (gv / gn[:, None]) * step[:, None]
        drift = P - P0
        dlen = np.linalg.norm(drift, axis=1, keepdims=True)
        too_far = dlen[:, 0] > 0.038
        if np.any(too_far):
            P[too_far] = P0[too_far] + drift[too_far] * (0.038 / dlen[too_far])

    # 2. High-detail surface normal n_hi(P*) at Nyquist-matched 6 mm stencil (crisp bevels & facets, zero sub-texel noise!)
    gv = _grad_indexed(field, P, active, eps=0.006)
    n_hi = gv / np.maximum(np.linalg.norm(gv, axis=1, keepdims=True), 1e-8)
    ndot = np.sum(n_hi * N_lo, axis=1, keepdims=True)
    bad = ndot[:, 0] < 0.08
    if np.any(bad):
        n_hi[bad] = n_hi[bad] + (0.12 - ndot[bad]) * N_lo[bad]
        n_hi[bad] /= np.maximum(np.linalg.norm(n_hi[bad], axis=1, keepdims=True), 1e-8)

    # 3. Volumetric SDF AO via fast trilinear lookup on the meso SDF volume (captures deep inter-block fissures!)
    vol = mesh_data["vol"]
    v_lo, v_sp = mesh_data["vol_lo"], mesh_data["vol_sp"]
    ao_steps = (0.016, 0.040, 0.088, 0.18, 0.34)
    ao_weights = (0.30, 0.26, 0.20, 0.14, 0.10)
    occ = np.zeros(len(P), dtype=np.float32)
    for dist, wt in zip(ao_steps, ao_weights):
        q = ((P + n_hi * dist) - v_lo[None, :]) / v_sp[None, :]
        coords = np.vstack([
            np.clip(q[:, 0], 0.0, vol.shape[0] - 1.001),
            np.clip(q[:, 1], 0.0, vol.shape[1] - 1.001),
            np.clip(q[:, 2], 0.0, vol.shape[2] - 1.001),
        ])
        fd = ndimage.map_coordinates(vol, coords, order=1, mode="nearest")
        occ += wt * np.clip((dist - fd) / dist, 0.0, 1.25)
    ao = np.clip(1.0 - 0.88 * occ, 0.06, 1.0)

    # 4. 3D SDF Laplacian curvature + Block ID
    eps_c = 0.012
    kc = float(eps_c / np.sqrt(3.0))
    ce = [np.array([kc, -kc, -kc], np.float32), np.array([-kc, -kc, kc], np.float32),
          np.array([-kc, kc, -kc], np.float32), np.array([kc, kc, kc], np.float32)]
    f_center, bid = _eval_indexed(field, P, active, return_block_id=True)
    f_sum = np.zeros(len(P), dtype=np.float32)
    for ej in ce:
        f_sum += _eval_indexed(field, P + ej, active)
    lap = (f_sum - 4.0 * f_center) / (eps_c * eps_c)
    curv = np.clip(0.5 + 0.045 * lap, 0.0, 1.0)

    blk_tone = np.ones(len(P), dtype=np.float32)
    valid_b = bid >= 0
    if np.any(valid_b):
        blk_tone[valid_b] = field.b_tone[bid[valid_b]]

    # 3. Project n_hi into glTF Tangent Space: (+T, -B_v, +N_lo)
    tx = np.sum(n_hi * T_lo, axis=1)
    ty = np.sum(n_hi * (-B_v), axis=1)
    tz = np.maximum(np.sum(n_hi * N_lo, axis=1), 0.05)
    t_norm = np.sqrt(tx * tx + ty * ty + tz * tz)
    tx, ty, tz = tx / t_norm, ty / t_norm, tz / t_norm

    nrm_img = np.zeros((res, res, 3), dtype=np.float32)
    nrm_img[:, :] = (0.5, 0.5, 1.0)
    nrm_img[ys, xs, 0] = 0.5 + 0.5 * tx
    nrm_img[ys, xs, 1] = 0.5 + 0.5 * ty
    nrm_img[ys, xs, 2] = 0.5 + 0.5 * tz
    nrm_img = dilate_uv_image(nrm_img, mask, radius_px=10)
    nrm_u8 = np.clip(nrm_img * 255.0 + 0.5, 0, 255).astype(np.uint8)

    # 4. Pack ORM: R = Cavity AO, G = Roughness, B = Curvature (0.5 flat, >0.5 convex arête, <0.5 fissure)
    # Dry freshly-fractured natural stone: matte-satin roughness ~0.78..0.92 (never wet/metallic foil!)
    edge_boost = np.clip((curv - 0.53) * 2.0, 0.0, 1.0)
    cleft_dust = np.clip((0.46 - curv) * 2.0, 0.0, 1.0)
    rough = np.clip(0.84 - 0.10 * edge_boost + 0.09 * cleft_dust - 0.04 * (blk_tone - 1.0), 0.66, 0.96)

    orm_img = np.zeros((res, res, 3), dtype=np.float32)
    orm_img[:, :] = (1.0, 0.72, 0.5)
    orm_img[ys, xs, 0] = ao
    orm_img[ys, xs, 1] = rough
    orm_img[ys, xs, 2] = curv
    orm_img = dilate_uv_image(orm_img, mask, radius_px=10)
    orm_u8 = np.clip(orm_img * 255.0 + 0.5, 0, 255).astype(np.uint8)

    # 5. Synthesize dark theater bedrock Albedo (dark slate/basalt-granite so film light stays star of the show,
    #    with subtle geological strata bands, per-block mineral variation, and crisp fracture-edge catch)
    strata_coord = P[:, 1] * 2.1 + 0.16 * P[:, 2] + 0.09 * np.sin(1.7 * P[:, 2])
    strata = 0.88 + 0.14 * np.sin(strata_coord * 2.0 * np.pi) + 0.07 * np.cos(strata_coord * 5.3)
    # Linear reflectance ~0.045..0.095 -> sRGB ~58..88 (matches theater exposure!)
    base_lin = np.array([0.064, 0.058, 0.054], dtype=np.float32)
    warm_lin = np.array([0.082, 0.071, 0.060], dtype=np.float32)
    mix_t = np.clip((blk_tone - 0.84) / 0.34, 0.0, 1.0)[:, None]
    rock_lin = (1.0 - mix_t) * base_lin[None, :] + mix_t * warm_lin[None, :]
    rock_lin *= strata[:, None]
    # Subtle lighter mineral dust/fresh cleavage along sharp convex arêtes, darker inside wet/deep fissures
    rock_lin *= (0.55 + 0.45 * ao[:, None]) * (1.0 + 0.24 * edge_boost[:, None])
    rock_srgb = np.clip(rock_lin, 0.0, 1.0) ** (1.0 / 2.2)

    alb_img = np.full((res, res, 3), 0.18, dtype=np.float32)
    alb_img[ys, xs] = rock_srgb
    alb_img = dilate_uv_image(alb_img, mask, radius_px=10)
    alb_u8 = np.clip(alb_img * 255.0 + 0.5, 0, 255).astype(np.uint8)

    print(f"  [{field.archetype}] baked {res}x{res} UV1 normal/ORM/albedo ({len(P)} texels, {time.time() - t0:.1f}s)")
    return dict(
        albedo=alb_u8,
        normal=nrm_u8,
        orm=orm_u8,
        coverage=float(mask.mean()),
        ao_mean=float(ao.mean()),
        curv_std=float(curv.std()),
    )
