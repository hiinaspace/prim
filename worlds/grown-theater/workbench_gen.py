#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Interactive Theater Procgen Workbench Generator (stage-cached, fast hot-reload).

Generates Prim's fractured-rock cinema theater with four modular, live-tunable layers:
  1. Rock: true 3D interlocking dipping diagonal tabular + rhombohedral Paris-2020 blocks
     (deep shadowed diagonal shelves/crevices, zero smooth concrete backing gaps, Direction-A
     dark fractured inset screen bezel, fast analytical SDF normal/AO/curvature bake,
     seamless fractured-slate micro-normal).
  2. Digital-Organic Lichen: seamless 1024x1024 organic Turing/Gray-Scott thallus tile paired
     with a UV1 macro colony mask using a coarse 45/90-degree octagonal/Manhattan metric
     (zero floating offset mesh, zero bilinear blur).
  3. Digital-Organic Fractal Fronds: 1024x1024 4-variant SDF + normal card atlas (45/90-degree
     branching chamfers + curved fiddlehead tips) instanced as low-poly curved 3D cards inside
     deep diagonal rock crevices across both walls & vault.
  4. Solid Acoustic Shelf-Coral / Bracket-Mushroom Baffles: stacked cantilevered matte
     mineral-ivory shelves along upper diagonal seams with coarse 45/90-degree chamfered
     planform, concentric stepped top terraces, and solid linear radial gill-flute undersides
     (zero pores/holes), plus independently dimmable warm ivory cove bounce light (R channel)
     and cool frond crevice bounce light (G channel) baked into the rock's emissive texture.
  5. Floor: satin-matte 60 cm bevelled dark granite stone tiles.

Stage caching:
  - Rock geometry/UV/bake caches to `<out>/rock_cache_<hash>.npz` (~6-14 s cold, 0 s warm).
  - Organic Turing lichen tile caches to `<out>/lichen_tile_<seed>.npz` (~1 s cold, 0 s warm).
  - Tweaking lichen, fronds, baffles, or floor regenerates and writes the .glb in ~1.5-2.5 s!
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
from multiprocessing import Pool
from pathlib import Path

import fast_simplification as fs
import numpy as np
import xatlas
from scipy import ndimage
from scipy.spatial import cKDTree
from skimage.measure import marching_cubes

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import chamber as chm  # noqa: E402
import paris_blocks as pb  # noqa: E402
import rock_bake as rb  # noqa: E402
import build_theater_r3 as r3  # noqa: E402
from build_theater_r2 import make_theater_chamber, taubin_smooth  # noqa: E402
from build_theater_r1 import make_micro_normal, make_tile_floor, strata_rotation  # noqa: E402
from glb3_out import Glb3  # noqa: E402


DEFAULT_PARAMS: dict = {
    # Rock macro/meso
    "rock_seed": 2026,
    "quality": "fast",          # "fast" (h=0.036, 95k tris, ~7s) or "high" (h=0.025, 130k tris, ~18s)
    "dip_deg": 24.0,            # diagonal tabular strata dip angle (deg)
    "plunge_deg": 6.5,          # slight plunge along room Z (deg)
    "shelf_depth": 0.34,        # deep overhanging diagonal shelf amplitude (m)
    "block_sharpness": 0.65,    # 0=softer rounded, 1=sharper fracture edges
    "meso_warp": 0.055,         # triplanar stepped cleavage warp amplitude (m)
    "screen_surround": 0.34,    # relief scale right around screen bezel (Direction A inset)
    # Digital-Organic Lichen (coarse 45/90 Manhattan envelope + organic fine Turing)
    "lichen_seed": 101,
    "lichen_manhattan": 0.72,   # 0=pure Euclidean circles, 1=crisp coarse 45/90 octagonal metric
    "lichen_density": 0.58,     # colony coverage across walls/vault
    "lichen_scale": 0.42,       # average colony radius (m)
    # Digital-Organic Fractal Fronds (Alpha-to-Coverage SDF cards in deep crevices)
    "frond_seed": 202,
    "frond_digital": 0.65,      # 0=soft organic fern, 1=crisp 45/90 chamfered branching
    "frond_clusters": 28,       # clusters across left/right walls & vault
    "frond_scale": 1.0,         # frond size multiplier
    # Solid Acoustic Shelf-Coral / Mushroom Baffles (upper walls & vault, zero holes)
    "baffle_seed": 303,
    "baffle_chamfer": 0.55,     # coarse 45/90 chamfered contour planform (0=organic, 1=faceted)
    "baffle_clusters": 12,      # clusters along upper diagonal seams
    "baffle_overhang": 0.50,    # max shelf cantilever reach (m)
    "baffle_tiers": 6,          # average shelves stacked per cluster
    # Floor & Lighting defaults written to glb markup
    "floor_tile_m": 0.60,
    "floor_roughness": 0.46,
    "screen_energy": 14.0,
}


def merge_params(overrides: dict | None) -> dict:
    p = dict(DEFAULT_PARAMS)
    if overrides:
        for k, v in overrides.items():
            if k in p and v is not None:
                p[k] = type(p[k])(v)
    return p


def _param_hash(d: dict, keys: list[str]) -> str:
    payload = json.dumps({k: d[k] for k in keys}, sort_keys=True).encode()
    return hashlib.sha1(payload).hexdigest()[:12]


# -------------------------------------------------------------------------------------------------
# 1. ROCK STAGE: True 3D interlocking dipping tabular + rhombohedral shelves (zero concrete gaps)

class DiagonalShelfRockField(r3.FullCaveRockField):
    """3-tier interlocking Paris-2020 fractured bedrock:
      - Tier 0 (foreground): dipped diagonal `tabular` slabs with deep varied shelf protrusion
        creating crisp 20-35 cm recessed diagonal ledges and shadowed crevices.
      - Tier 1 (mid-depth): interlocking tilted `rhombohedral` chipped blocks filling every gap
        between Tier 0 slabs so zero smooth backing ever appears.
      - Tier 2 (deep core): dense overlapping blocks behind Tier 1 + deep fallback core so
        deepest fissures bottom out on fractured rock with zero sky/void holes.
    """

    def __init__(self, params: dict):
        self.params = params
        seed = int(params["rock_seed"])
        self.seed = seed
        self.ch = make_theater_chamber()
        self.bed_map, self.steep_map = pb.make_meso_warp_maps(seed=seed + 31, res=256)
        self.R = strata_rotation(float(params["dip_deg"]), float(params["plunge_deg"]))
        self.bed_normal = (self.R @ np.array([0.0, 1.0, 0.0], np.float32)).astype(np.float32)

        sharp = float(np.clip(params["block_sharpness"], 0.0, 1.0))
        sr_mul = 0.58 - 0.36 * sharp  # higher sharpness -> tighter bevel radius (0.22..0.58)
        shelf_d = float(params["shelf_depth"])

        rng = np.random.default_rng(seed + 404)
        placed: list[pb.ImplicitBlock] = []
        tier_of: list[int] = []

        # (archetype, tile_s, seed_off, center, hf_lo, hf_hi, sr_lo, sr_hi, use_dip_rot, depth_jitter)
        specs = [
            ("tabular",      4.6,    0, ( 0.00, 2.00,  0.20), -0.44,  0.22, 0.007, 0.018, True,  shelf_d),
            ("rhombohedral", 3.5,  777, ( 1.07, 1.43,  1.29), -0.68,  0.04, 0.009, 0.022, True,  shelf_d * 0.45),
            ("rhombohedral", 4.1, 1337, (-0.85, 2.71, -1.07), -0.94, -0.14, 0.012, 0.026, False, shelf_d * 0.25),
        ]

        for k, (arch, ts, soff, ctr, hf_lo, hf_hi, sr_lo, sr_hi, use_rot, djit) in enumerate(specs):
            raw = pb.generate_block_tile(arch, seed=seed + soff, tile_size=ts)
            ctr_v = np.array(ctr, np.float32)
            R = self.R if use_rot else np.eye(3, dtype=np.float32)
            span = int(np.ceil(10.5 / ts))
            centers = np.array([b.center for b in raw], np.float32)
            # Assign per-bed shelf protrusion so contiguous slabs along a bed jut out together
            for ix in range(-span, span + 1):
                for iy in range(-span, span + 1):
                    for iz in range(-span, span + 1):
                        offset = ctr_v + np.array([ix * ts, iy * ts, iz * ts], np.float32)
                        c_w = (centers + offset) @ R.T
                        ok = (
                            (c_w[:, 0] > -6.8) & (c_w[:, 0] < 7.8)
                            & (c_w[:, 1] > -0.6) & (c_w[:, 1] < 6.4)
                            & (c_w[:, 2] > -6.55) & (c_w[:, 2] < 7.1)
                        )
                        if not np.any(ok):
                            continue
                        sel = np.nonzero(ok)[0]
                        fh = -self.wall_ceil_sdf(
                            c_w[sel, 0].astype(np.float32),
                            c_w[sel, 1].astype(np.float32),
                            c_w[sel, 2].astype(np.float32),
                        )
                        for kk, j in enumerate(sel):
                            cw = c_w[j]
                            # Keep immediate screen quad & bezel cleanly clear while fractured surround frames right up to it
                            if abs(cw[0]) < 2.42 and 0.42 < cw[1] < 3.28 and cw[2] < -5.18:
                                continue
                            # Deterministic bed-coherent shelf push for deep diagonal shelves
                            bed_idx = int(np.floor((cw @ self.bed_normal) / 0.52))
                            bed_hash = np.sin(bed_idx * 12.9898 + seed * 0.13) * 43758.5453
                            bed_frac = bed_hash - np.floor(bed_hash)
                            push = (bed_frac - 0.42) * djit + rng.uniform(-0.04, 0.04)
                            f_eff = float(fh[kk]) + push
                            if f_eff < hf_lo or f_eff > hf_hi:
                                continue
                            blk = raw[j]
                            n_w = (blk.normals @ R.T).astype(np.float32)
                            # Shift block slightly inward/outward along wall normal via bed shelf push
                            off_w = (blk.offsets + blk.normals @ offset).astype(np.float32)
                            sr_w = float(np.clip(blk.smooth_r * sr_mul, sr_lo, sr_hi))
                            pad = sr_w + 0.20
                            lo_l = blk.bbox_lo - blk.center + centers[j] + offset - pad
                            hi_l = blk.bbox_hi - blk.center + centers[j] + offset + pad
                            corners = np.array(
                                [[x, y, z] for x in (lo_l[0], hi_l[0]) for y in (lo_l[1], hi_l[1]) for z in (lo_l[2], hi_l[2])],
                                np.float32,
                            ) @ R.T
                            placed.append(
                                pb.ImplicitBlock(
                                    normals=n_w,
                                    offsets=off_w,
                                    smooth_r=sr_w,
                                    bbox_lo=corners.min(axis=0),
                                    bbox_hi=corners.max(axis=0),
                                    center=cw.astype(np.float32),
                                    inscribed_r=blk.inscribed_r,
                                    phase_shift=rng.uniform(0.0, 1.0, size=3).astype(np.float32),
                                )
                            )
                            tier_of.append(k)

        self.blocks = placed
        self.tier_of = np.array(tier_of, np.int32)
        self.b_lo = np.array([b.bbox_lo for b in placed], dtype=np.float32)
        self.b_hi = np.array([b.bbox_hi for b in placed], dtype=np.float32)
        self.b_tone = rng.uniform(0.84, 1.18, size=len(placed)).astype(np.float32)
        self.warp_macro = float(params["meso_warp"])
        self.base_inf = 0.028
        self.tex_scale_macro = 0.56
        self.screen_surround = float(params["screen_surround"])
        print(f"  DiagonalShelfRockField: {len(placed)} interlocking blocks (dip={params['dip_deg']} deg, shelf_depth={shelf_d:.2f} m)")

    def cave_relief_mask(self, P: np.ndarray) -> np.ndarray:
        x, y, z = P[:, 0], P[:, 1], P[:, 2]
        dx = np.maximum(np.abs(x) - 2.35, 0.0)
        dy = np.maximum(np.maximum(0.45 - y, y - 3.20), 0.0)
        dz = np.maximum(z + 5.95, 0.0)
        d_screen = np.sqrt(dx * dx + dy * dy + dz * dz)
        t_scr = np.clip((d_screen - 0.25) / 1.75, 0.0, 1.0)
        t_scr = t_scr * t_scr * (3.0 - 2.0 * t_scr)
        s0 = self.screen_surround
        return (s0 + (1.0 - s0) * t_scr).astype(np.float32)

    def backing_sdf(self, P: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        x, y, z = P[:, 0], P[:, 1], P[:, 2]
        f_host = (-self.wall_ceil_sdf(x, y, z)).astype(np.float32)
        rm = self.cave_relief_mask(P)
        # Deep faceted backup bedrock (20 cm behind host so Tier 1/2 interlocking blocks dominate crevices)
        pr = P @ self.R
        s1 = np.abs(np.sin(pr[:, 1] * 3.1 + 0.4 * pr[:, 0]))
        s2 = np.abs(np.sin(pr[:, 0] * 2.3 - 1.4 * pr[:, 2]))
        rough_back = 0.048 * (s1 + s2 - 0.9)
        f_back = f_host + (0.18 + rough_back) * rm
        return f_host, rm, f_back.astype(np.float32)

    def eval_slab(self, P: np.ndarray) -> np.ndarray:
        f_host, rm, best = self.backing_sdf(P)
        band = np.abs(f_host) < 0.95
        if not np.any(band):
            return np.minimum(best, P[:, 1].astype(np.float32))
        b_idx = np.nonzero(band)[0]
        Pb = P[b_idx]
        rmb = rm[b_idx]
        p_lo, p_hi = Pb.min(axis=0), Pb.max(axis=0)

        warp_macro = self.warp_macro
        base_inf = self.base_inf
        tex_scale = self.tex_scale_macro
        max_reach = base_inf + warp_macro + 0.06

        for bi, blk in enumerate(self.blocks):
            lo, hi = self.b_lo[bi], self.b_hi[bi]
            if hi[0] < p_lo[0] or lo[0] > p_hi[0] or hi[1] < p_lo[1] or lo[1] > p_hi[1] or hi[2] < p_lo[2] or lo[2] > p_hi[2]:
                continue
            mask = (
                (Pb[:, 0] >= lo[0]) & (Pb[:, 0] <= hi[0])
                & (Pb[:, 1] >= lo[1]) & (Pb[:, 1] <= hi[1])
                & (Pb[:, 2] >= lo[2]) & (Pb[:, 2] <= hi[2])
            )
            if not np.any(mask):
                continue
            loc = np.nonzero(mask)[0]
            gidx = b_idx[loc]
            Pm = Pb[loc]
            d0, g0 = pb.block_val_and_grad(blk, Pm)
            near = d0 < (best[gidx] + max_reach)
            if not np.any(near):
                continue
            loc2 = loc[near]
            gidx2 = gidx[near]
            Pn = Pm[near]
            gn = g0[near]
            n_unit = gn / np.maximum(np.linalg.norm(gn, axis=1, keepdims=True), 1e-8)
            r_mac = pb.triplanar_relief(Pn, n_unit, blk.phase_shift, self.bed_map, self.steep_map, tex_scale)
            s = (base_inf + warp_macro * r_mac) * rmb[loc2]
            dw = pb.block_val_only(blk, Pn - n_unit * s[:, None]).astype(np.float32)
            # Smoothly recede protrusions near screen plane so screen is never clipped
            dw_masked = dw + (1.0 - rmb[loc2]) * 0.24
            best[gidx2] = np.minimum(best[gidx2], dw_masked)

        # Clean flat floor plane at y = 0
        best = np.minimum(best, P[:, 1].astype(np.float32))
        return best


_FIELD: DiagonalShelfRockField | None = None


def _eval_z_slab_worker(args):
    xs, ys, zs_slice = args
    X, Y, Z = np.meshgrid(xs, ys, zs_slice, indexing="ij")
    P = np.column_stack([X.ravel(), Y.ravel(), Z.ravel()])
    return _FIELD.eval_slab(P).reshape(len(xs), len(ys), len(zs_slice))


def _sample_vol(vol: np.ndarray, lo: np.ndarray, sp: np.ndarray, pts: np.ndarray) -> np.ndarray:
    q = (pts - lo[None, :]) / sp[None, :]
    coords = np.vstack([
        np.clip(q[:, 0], 0.0, vol.shape[0] - 1.001),
        np.clip(q[:, 1], 0.0, vol.shape[1] - 1.001),
        np.clip(q[:, 2], 0.0, vol.shape[2] - 1.001),
    ])
    return ndimage.map_coordinates(vol, coords, order=1, mode="nearest").astype(np.float32)


def _vol_grad_tet(vol: np.ndarray, lo: np.ndarray, sp: np.ndarray, pts: np.ndarray, eps: float) -> np.ndarray:
    k = float(eps / np.sqrt(3.0))
    es = (
        np.array([k, -k, -k], np.float32),
        np.array([-k, -k, k], np.float32),
        np.array([-k, k, -k], np.float32),
        np.array([k, k, k], np.float32),
    )
    g = np.zeros_like(pts, dtype=np.float32)
    for e in es:
        f = _sample_vol(vol, lo, sp, pts + e[None, :])
        g += f[:, None] * e[None, :]
    return g / (4.0 * k * k)


def build_rock_stage(params: dict, out_dir: Path, n_workers: int) -> dict:
    """Build or load cached rock mesh + fast analytical SDF bake."""
    global _FIELD
    rock_keys = ["rock_seed", "quality", "dip_deg", "plunge_deg", "shelf_depth", "block_sharpness", "meso_warp", "screen_surround"]
    rhash = _param_hash(params, rock_keys)
    cache_path = out_dir / f"rock_cache_{rhash}.npz"
    if cache_path.exists():
        print(f"  [cache hit] rock_cache_{rhash}.npz")
        z = np.load(cache_path)
        return {k: z[k] for k in z.files}

    t0 = time.time()
    high = params["quality"] == "high"
    h = 0.026 if high else 0.036
    target_tris = 128000 if high else 95000
    res = 2048

    _FIELD = DiagonalShelfRockField(params)
    lo = np.array([-6.35, -0.08, -6.25], dtype=np.float32)
    hi = np.array([7.35, 6.15, 6.75], dtype=np.float32)
    nx = int(np.ceil((hi[0] - lo[0]) / h)) + 1
    ny = int(np.ceil((hi[1] - lo[1]) / h)) + 1
    nz = int(np.ceil((hi[2] - lo[2]) / h)) + 1
    xs = np.linspace(lo[0], hi[0], nx, dtype=np.float32)
    ys = np.linspace(lo[1], hi[1], ny, dtype=np.float32)
    zs = np.linspace(lo[2], hi[2], nz, dtype=np.float32)
    print(f"  SDF grid {nx}x{ny}x{nz} (h={h * 100:.1f} cm), {n_workers} workers...")

    slab_sz = max(8, nz // (n_workers * 3))
    slabs = [(xs, ys, zs[z0:min(z0 + slab_sz, nz)]) for z0 in range(0, nz, slab_sz)]
    with Pool(n_workers) as pool:
        vol = np.concatenate(pool.map(_eval_z_slab_worker, slabs), axis=2)
    sp = np.array([float(xs[1] - xs[0]), float(ys[1] - ys[0]), float(zs[1] - zs[0])], dtype=np.float32)
    print(f"  SDF done in {time.time() - t0:.1f}s")

    # Marching cubes -> orient inward -> remove flat floor cap -> light Taubin -> QEM decimate
    V, F, _, _ = marching_cubes(vol, level=0.0, spacing=tuple(sp.tolist()))
    V = V.astype(np.float32) + lo[None, :]
    F = F.astype(np.int32)
    tri = V[F]
    fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    cent = tri.mean(axis=1)
    if float(np.mean(np.sum(fn * (np.array([0.0, 1.8, 0.0], np.float32)[None, :] - cent), axis=1))) < 0.0:
        F = F[:, [0, 2, 1]]
        tri = V[F]
        fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    fn_u = fn / np.maximum(np.linalg.norm(fn, axis=1, keepdims=True), 1e-12)
    F = F[~((cent[:, 1] < 0.028) & (fn_u[:, 1] > 0.86))]
    V[np.abs(V[:, 1]) < 0.020, 1] = 0.0
    V, F = rb.weld_and_clean(V, F)
    raw_tris = len(F)
    V = taubin_smooth(V, F, iters=2, lam=0.30, mu=-0.32)

    v_s, f_s = V.astype(np.float32), F.astype(np.uint32)
    for _ in range(8):
        if len(f_s) <= target_tris:
            break
        red = min(0.85, 1.0 - target_tris / len(f_s))
        v_s, f_s = fs.simplify(v_s, f_s, target_reduction=red, agg=7)
        v_s, f_s = v_s.astype(np.float32), f_s.astype(np.uint32)
    V_lo, F_lo = rb.weld_and_clean(v_s.astype(np.float32), f_s.astype(np.int32))

    tri = V_lo[F_lo]
    fn_raw = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    vn = np.zeros_like(V_lo)
    for c in range(3):
        np.add.at(vn, F_lo[:, c], fn_raw)
    vn /= np.maximum(np.linalg.norm(vn, axis=1, keepdims=True), 1e-12)

    vmapping, indices, uvs = xatlas.parametrize(V_lo, F_lo.astype(np.uint32))
    pos = V_lo[vmapping].astype(np.float32)
    nrm = vn[vmapping].astype(np.float32)
    uv = uvs.astype(np.float32)
    idx = indices.astype(np.int32)
    print(f"  mesh+xatlas {raw_tris} -> {len(idx)} tris ({time.time() - t0:.1f}s)")

    # Fast vectorized UV1 bake directly from continuous SDF vol + fractographic normal crispness (~1.5s!)
    tan_dummy = np.zeros((len(pos), 4), dtype=np.float32)
    tan_dummy[:, 0] = 1.0
    tan_dummy[:, 3] = 1.0
    rast = rb.rasterize_uv_attributes(pos, nrm, tan_dummy, uv, idx, res=res)
    mask = rast["mask"]
    ys, xs_uv = np.nonzero(mask)
    P0 = rast["pos"][ys, xs_uv].astype(np.float32)
    N_lo = rast["nrm"][ys, xs_uv].astype(np.float32)
    N_lo /= np.maximum(np.linalg.norm(N_lo, axis=1, keepdims=True), 1e-8)

    # Lightly pre-smooth a copy of vol ONLY for gradient evaluation (0.45 voxel kills MC voxel teeth without softening shelves)
    vol_g = ndimage.gaussian_filter(vol, sigma=0.45).astype(np.float32)
    P = P0.copy()
    for _ in range(2):
        fv = _sample_vol(vol, lo, sp, P)
        gv = _vol_grad_tet(vol_g, lo, sp, P, eps=float(h * 0.65))
        gn = np.maximum(np.linalg.norm(gv, axis=1), 1e-6)
        step = np.clip(fv / gn, -0.028, 0.028)
        P -= (gv / gn[:, None]) * step[:, None]
        drift = P - P0
        dlen = np.linalg.norm(drift, axis=1, keepdims=True)
        far = dlen[:, 0] > 0.042
        if np.any(far):
            P[far] = P0[far] + drift[far] * (0.042 / dlen[far])

    gv = _vol_grad_tet(vol_g, lo, sp, P, eps=float(h * 0.72))
    n_hi = gv / np.maximum(np.linalg.norm(gv, axis=1, keepdims=True), 1e-8)
    # Anti-speckle guard: blend any grazing/disagreeing texel smoothly toward mesh normal
    ndot = np.sum(n_hi * N_lo, axis=1)
    wgt = np.clip((ndot - 0.35) / 0.35, 0.0, 1.0)
    wgt = wgt * wgt * (3.0 - 2.0 * wgt)
    n_hi = n_hi * wgt[:, None] + N_lo * (1.0 - wgt[:, None])
    n_hi /= np.maximum(np.linalg.norm(n_hi, axis=1, keepdims=True), 1e-8)

    # 5-tap volumetric SDF AO (detects deep diagonal shelves and shadow crevices accurately!)
    occ = np.zeros(len(P), dtype=np.float32)
    for dist, wt in zip((0.03, 0.075, 0.16, 0.32, 0.54), (0.26, 0.25, 0.22, 0.16, 0.11)):
        fd = _sample_vol(vol, lo, sp, P + n_hi * dist)
        occ += wt * np.clip((dist - fd) / dist, 0.0, 1.25)
    ao = np.clip(1.0 - 0.84 * occ, 0.14, 1.0)

    # 3D SDF Laplacian curvature (convex edges > 0.5, deep concave fissures < 0.5)
    eps_c = max(0.030, float(h * 1.1))
    kc = float(eps_c / np.sqrt(3.0))
    f_c = _sample_vol(vol_g, lo, sp, P)
    f_sum = np.zeros_like(f_c)
    for ej in (
        np.array([kc, -kc, -kc], np.float32),
        np.array([-kc, -kc, kc], np.float32),
        np.array([-kc, kc, -kc], np.float32),
        np.array([kc, kc, kc], np.float32),
    ):
        f_sum += _sample_vol(vol_g, lo, sp, P + ej[None, :])
    lap = (f_sum - 4.0 * f_c) / (eps_c * eps_c)
    curv = np.clip(0.5 + 0.055 * lap, 0.0, 1.0)

    # Neutral dark charcoal-slate stratified albedo (mid-dark reflectance ~0.095-0.135 linear so 14x screen light shines cleanly!)
    bed_n = _FIELD.bed_normal
    sc = (P @ bed_n) * 2.15 + 0.12 * np.sin(P[:, 2] * 1.3 + P[:, 0] * 0.9)
    band = np.floor(sc)
    bh = np.sin(band * 12.9898 + 4.1414 + int(params["rock_seed"]) * 0.07) * 43758.5453
    bed_tone = 0.76 + 0.44 * (bh - np.floor(bh))
    frac = sc - band
    bed_seam = 0.78 + 0.22 * np.clip(np.minimum(frac, 1.0 - frac) * 10.0, 0.0, 1.0)

    # Nearest block tone via fast KDTree on block centers
    bt = cKDTree(np.array([b.center for b in _FIELD.blocks], dtype=np.float32))
    _, bidx = bt.query(P, workers=min(4, n_workers))
    blk_tone = _FIELD.b_tone[bidx]

    edge_boost = np.clip((curv - 0.53) * 2.2, 0.0, 1.0)
    cleft_dust = np.clip((0.46 - curv) * 2.2, 0.0, 1.0)
    rough = np.clip(0.84 - 0.10 * edge_boost + 0.09 * cleft_dust - 0.04 * (blk_tone - 1.0), 0.68, 0.96)

    base_lin = np.array([0.088, 0.092, 0.100], dtype=np.float32)  # crisp cool charcoal slate
    warm_lin = np.array([0.116, 0.117, 0.120], dtype=np.float32)
    mix_t = np.clip((blk_tone - 0.84) / 0.34, 0.0, 1.0)[:, None]
    rock_lin = ((1.0 - mix_t) * base_lin[None, :] + mix_t * warm_lin[None, :]) * (bed_tone * bed_seam)[:, None]
    # Gently darker right around screen bezel (Direction A calm inset surround)
    calm_z = np.clip((P[:, 2] + 5.75) / 1.9, 0.0, 1.0)[:, None]
    rock_lin = rock_lin * (0.58 + 0.42 * calm_z)
    rock_lin *= (0.56 + 0.44 * ao[:, None]) * (1.0 + 0.18 * edge_boost[:, None])
    alb_srgb = np.clip(rock_lin, 0.0, 1.0) ** (1.0 / 2.2)

    def pack_u8(vals: np.ndarray, fill: float) -> np.ndarray:
        img = np.full((res, res, 3), fill, dtype=np.float32)
        img[ys, xs_uv] = vals
        return np.clip(rb.dilate_uv_image(img, mask, radius_px=10) * 255.0 + 0.5, 0, 255).astype(np.uint8)

    nrm_u8 = pack_u8(np.clip(n_hi * 0.5 + 0.5, 0.0, 1.0), 0.5)
    orm_u8 = pack_u8(np.stack([ao, rough, curv], axis=1), 0.5)
    alb_u8 = pack_u8(alb_srgb, 0.16)
    micro_u8 = make_micro_normal(res=1024, seed=int(params["rock_seed"]) + 4242)

    print(f"  fast rock bake done in {time.time() - t0:.1f}s (ao_mean={ao.mean():.3f})")
    data = dict(
        pos=pos, nrm=nrm, uv=uv, idx=idx,
        ys=ys.astype(np.int32), xs=xs_uv.astype(np.int32),
        P=P, n_hi=n_hi, ao=ao, curv=curv, alb_lin=rock_lin.astype(np.float32),
        nrm_u8=nrm_u8, orm_u8=orm_u8, alb_u8=alb_u8, micro_u8=micro_u8,
        vol=vol, lo=lo, sp=sp, R=self_R(_FIELD), bed_normal=bed_n,
        res=np.array([res], np.int32), raw_tris=np.array([raw_tris], np.int32),
        n_blocks=np.array([len(_FIELD.blocks)], np.int32),
    )
    np.savez(cache_path, **data)
    return data


def self_R(fld: DiagonalShelfRockField) -> np.ndarray:
    return fld.R.astype(np.float32)


# -------------------------------------------------------------------------------------------------
# 2. LICHEN STAGE: Seamless high-res organic Turing tile + coarse 45/90 Manhattan colony mask

def build_lichen_tile(seed: int, out_dir: Path) -> np.ndarray:
    """Seamless 1024x1024 RGBA organic Turing/Gray-Scott lichen tile:
      R = crisp velvety labyrinthine thallus ridge height (0..1)
      G = fine organic crust granule / fruiting nodes (0..1)
      B, A = tangent-space ridge slope (normal perturbation XY encoded 0..255)
    Uses Karl Sims' true coral/labyrinth regime (Du=1.0, Dv=0.5, F=0.0545, K=0.062) so
    lush interconnected Turing worms fill the tile cleanly (~1.4s cold, 0s warm).
    """
    cache_path = out_dir / f"lichen_tile_v2_{seed}.npz"
    if cache_path.exists():
        return np.load(cache_path)["tile"]

    t0 = time.time()
    rng = np.random.default_rng(seed)
    n = 256
    U = np.ones((n, n), dtype=np.float32)
    V = np.zeros((n, n), dtype=np.float32)
    yy, xx = np.ogrid[:n, :n]
    for _ in range(44):
        cy, cx = rng.integers(0, n), rng.integers(0, n)
        dy = np.minimum(np.abs(yy - cy), n - np.abs(yy - cy))
        dx = np.minimum(np.abs(xx - cx), n - np.abs(xx - cx))
        m = (dx * dx + dy * dy) < rng.integers(14, 34)
        U[m] = 0.50
        V[m] = 0.25
    V += rng.random((n, n)).astype(np.float32) * 0.015

    # True Karl Sims Gray-Scott labyrinthine coral/lichen regime (Du=1.0, Dv=0.5, dt=0.85)
    F, K, Du, Dv, dt = 0.0545, 0.0620, 1.0, 0.5, 0.85
    for s in range(3200):
        lu = (
            0.20 * (np.roll(U, 1, 0) + np.roll(U, -1, 0) + np.roll(U, 1, 1) + np.roll(U, -1, 1))
            + 0.05 * (np.roll(np.roll(U, 1, 0), 1, 1) + np.roll(np.roll(U, 1, 0), -1, 1)
                      + np.roll(np.roll(U, -1, 0), 1, 1) + np.roll(np.roll(U, -1, 0), -1, 1))
            - U
        )
        lv = (
            0.20 * (np.roll(V, 1, 0) + np.roll(V, -1, 0) + np.roll(V, 1, 1) + np.roll(V, -1, 1))
            + 0.05 * (np.roll(np.roll(V, 1, 0), 1, 1) + np.roll(np.roll(V, 1, 0), -1, 1)
                      + np.roll(np.roll(V, -1, 0), 1, 1) + np.roll(np.roll(V, -1, 0), -1, 1))
            - V
        )
        uvv = U * V * V
        U += dt * (Du * lu - uvv + F * (1.0 - U))
        V += dt * (Dv * lv + uvv - (F + K) * V)
        if s % 400 == 0:
            np.clip(U, 0.0, 1.0, out=U)
            np.clip(V, 0.0, 1.0, out=V)

    lo, hi = np.percentile(V, 4.0), np.percentile(V, 98.0)
    vn = np.clip((V - lo) / max(hi - lo, 1e-6), 0.0, 1.0).astype(np.float32)
    out_res = 1024
    pad = 12
    vp = np.pad(vn, pad, mode="wrap")
    scale = out_res / n
    vz = ndimage.zoom(vp, scale, order=3)
    p2 = int(round(pad * scale))
    h_base = np.clip(vz[p2:p2 + out_res, p2:p2 + out_res], 0.0, 1.0).astype(np.float32)
    # Lush connected Turing thallus ridges with crisp valleys
    h_ridge = np.clip((h_base - 0.10) / 0.76, 0.0, 1.0)
    h_ridge = h_ridge * h_ridge * (3.0 - 2.0 * h_ridge)

    # Fine velvety mineral crust granule texture (periodic FFT noise)
    fx = np.fft.fftfreq(out_res) * out_res
    kx, ky = np.meshgrid(fx, fx, indexing="xy")
    kr = np.hypot(kx, ky)
    amp = np.where((kr >= 22.0) & (kr <= 260.0), np.maximum(kr, 1.0) ** -1.35, 0.0)
    ph = rng.uniform(0.0, 2.0 * np.pi, (out_res, out_res))
    gr = np.fft.ifft2(amp * (np.cos(ph) + 1j * np.sin(ph))).real.astype(np.float32)
    gr = (gr - gr.mean()) / max(gr.std(), 1e-6)
    grain = np.clip(0.5 + 0.20 * gr, 0.0, 1.0)

    h_tot = h_ridge * 0.86 + grain * 0.14 * h_ridge
    gx = (np.roll(h_tot, -1, axis=1) - np.roll(h_tot, 1, axis=1)) * 4.2
    gy = (np.roll(h_tot, -1, axis=0) - np.roll(h_tot, 1, axis=0)) * 4.2
    nx_c = np.clip(-gx * 0.5 + 0.5, 0.0, 1.0)
    ny_c = np.clip(gy * 0.5 + 0.5, 0.0, 1.0)

    tile = np.stack([h_ridge, grain, nx_c, ny_c], axis=-1)
    tile_u8 = np.clip(tile * 255.0 + 0.5, 0, 255).astype(np.uint8)
    np.savez(cache_path, tile=tile_u8)
    print(f"  built lush organic Turing lichen tile 1024x1024 (fill={(h_ridge > 0.35).mean():.2f}) in {time.time() - t0:.1f}s")
    return tile_u8


def build_lichen_mask(rock: dict, params: dict) -> tuple[np.ndarray, np.ndarray]:
    """Build UV1 macro lichen colony mask using a coarse 45/90-degree octagonal/Manhattan metric
    aligned to the dipping strata frame, stopping cleanly at sharp rock fracture edges!
    Returns (mask_u8 (res,res,3), lichen_bounce_u1 (N_tex,)).
    """
    rng = np.random.default_rng(int(params["lichen_seed"]) + 19)
    P = rock["P"]
    n_hi = rock["n_hi"]
    ao = rock["ao"]
    curv = rock["curv"]
    ys, xs = rock["ys"], rock["xs"]
    res = int(rock["res"][0])
    R_strata = rock["R"]

    density = float(np.clip(params["lichen_density"], 0.0, 1.0))
    manh_blend = float(np.clip(params["lichen_manhattan"], 0.0, 1.0))
    base_rad = float(params["lichen_scale"])

    # Candidate rock faces across BOTH walls & ceiling vault (stay clear of screen bezel z < -4.2 and floor y < 0.25)
    cand_m = (
        (P[:, 2] > -4.35) & (P[:, 2] < 5.75)
        & (P[:, 1] > 0.25) & (P[:, 1] < 4.55)
        & (ao > 0.34) & (ao < 0.86)
        & (curv > 0.44) & (curv < 0.62)
    )
    cidx = np.nonzero(cand_m)[0]
    n_seeds = max(12, int(round(85 * (0.25 + 1.15 * density))))
    # Subsample candidates for fast Poisson seed picking
    sub = rng.choice(cidx, size=min(len(cidx), 18000), replace=False) if len(cidx) > 0 else np.array([], np.int32)
    seeds_p, seeds_n, seeds_r, seeds_tone = [], [], [], []
    min_d = max(0.32, base_rad * 1.15)
    # Guarantee several hero colonies near the left wall close-up & mid view
    hero_zone = sub[(P[sub, 0] < -2.4) & (P[sub, 2] > -3.5) & (P[sub, 2] < 0.8) & (P[sub, 1] > 0.9) & (P[sub, 1] < 2.8)]
    order = np.concatenate([hero_zone[:400], sub]) if len(hero_zone) else sub
    for si in order:
        pt = P[si]
        if all(np.linalg.norm(pt - sp) > min_d * rng.uniform(0.75, 1.25) for sp in seeds_p):
            seeds_p.append(pt)
            seeds_n.append(n_hi[si])
            seeds_r.append(base_rad * rng.uniform(0.55, 1.45))
            seeds_tone.append(rng.uniform(0.0, 1.0))
            if len(seeds_p) >= n_seeds:
                break

    if not seeds_p:
        empty = np.zeros((res, res, 3), dtype=np.uint8)
        return empty, np.zeros(len(P), dtype=np.float32)

    SP = np.asarray(seeds_p, dtype=np.float32)
    SN = np.asarray(seeds_n, dtype=np.float32)
    SR = np.asarray(seeds_r, dtype=np.float32)
    ST = np.asarray(seeds_tone, dtype=np.float32)

    # Fast nearest-seed evaluation in local strata-aligned tangent frame
    tree = cKDTree(SP)
    dists, sidx = tree.query(P, k=1)
    diff = P - SP[sidx]
    # Rotate difference into dipping strata coordinate frame so coarse 45/90 edges align with geologic strata!
    d_local = diff @ R_strata
    # Project onto seed facet tangent plane so colonies stop cleanly across steep rock angle jumps
    sn_sel = SN[sidx]
    n_agree = np.clip((np.sum(n_hi * sn_sel, axis=1) - 0.52) / 0.36, 0.0, 1.0)
    # Euclidean vs Octagonal 45/90-degree (chamfered Manhattan L_inf + L_1/sqrt(2)) distance in 3D strata space
    ax = np.abs(d_local[:, 0])
    ay = np.abs(d_local[:, 1])
    az = np.abs(d_local[:, 2])
    d_euclid = dists.astype(np.float32)
    # Regular chamfered 45/90 metric: max of axis-aligned and 45-degree diagonal projections
    d_oct = np.maximum.reduce([
        ax, ay, az,
        (ax + ay) * 0.70710678,
        (ay + az) * 0.70710678,
        (ax + az) * 0.70710678,
    ])
    # Slightly smoother p-norm blend keeps coarse 45/90 silhouette friendly and non-low-poly
    d_metric = (1.0 - manh_blend) * d_euclid + manh_blend * (d_oct * 1.06)

    # Gentle coarse spatial modulation (breaks up identical shapes while keeping coarse 45/90 structure!)
    p_rot = P @ R_strata
    wob = 0.08 * np.sin(p_rot[:, 0] * 4.5 + p_rot[:, 2] * 3.8) + 0.05 * np.cos(p_rot[:, 1] * 6.2 - p_rot[:, 0] * 3.1)
    r_eff = SR[sidx] * (1.0 + wob * (1.0 - 0.45 * manh_blend))
    field = np.clip(1.0 - d_metric / np.maximum(r_eff, 0.05), 0.0, 1.0)

    # Stop cleanly at sharp fracture edges (extreme curvature) and near screen/floor
    edge_gate = np.clip((curv - 0.36) / 0.10, 0.0, 1.0) * np.clip((0.72 - curv) / 0.10, 0.0, 1.0)
    zone_gate = np.clip((P[:, 2] + 4.55) / 0.85, 0.0, 1.0) * np.clip((P[:, 1] - 0.14) / 0.25, 0.0, 1.0)
    colony = np.clip(field * n_agree * edge_gate * zone_gate * 1.18, 0.0, 1.0)

    mask_bool = np.zeros((res, res), dtype=bool)
    mask_bool[ys, xs] = True
    img = np.zeros((res, res, 3), dtype=np.float32)
    img[ys, xs, 0] = colony
    img[ys, xs, 1] = ST[sidx]
    img[ys, xs, 2] = np.clip((colony - 0.38) * 3.0, 0.0, 1.0)
    img_u8 = np.clip(rb.dilate_uv_image(img, mask_bool, radius_px=8) * 255.0 + 0.5, 0, 255).astype(np.uint8)
    lichen_bounce = np.clip(np.exp(-((colony - 0.45) / 0.14) ** 2) * (colony > 0.22), 0.0, 1.0).astype(np.float32)
    return img_u8, lichen_bounce


# -------------------------------------------------------------------------------------------------
# 3. FRACTAL FRONDS STAGE: 4-variant 1024x1024 SDF+Normal atlas + low-poly curved 3D crevice cards

def _draw_capsule(dist_grid: np.ndarray, ux: np.ndarray, uy: np.ndarray,
                  p0: tuple[float, float], p1: tuple[float, float], r0: float, r1: float) -> np.ndarray:
    ax, ay = p0
    bx, by = p1
    dx, dy = bx - ax, by - ay
    l2 = dx * dx + dy * dy + 1e-12
    t = np.clip(((ux - ax) * dx + (uy - ay) * dy) / l2, 0.0, 1.0)
    px = ax + t * dx
    py = ay + t * dy
    r = r0 + t * (r1 - r0)
    d = np.hypot(ux - px, uy - py) - r
    return np.minimum(dist_grid, d)


def _draw_chamfer_leaf(dist_grid: np.ndarray, ux: np.ndarray, uy: np.ndarray,
                       p0: tuple[float, float], p1: tuple[float, float],
                       width: float, digital: float) -> np.ndarray:
    """Signed distance to a single leaflet blade blending smooth lanceolate leaf with crisp 45/90 chamfered diamond."""
    ax, ay = p0
    bx, by = p1
    dx, dy = bx - ax, by - ay
    L = float(np.hypot(dx, dy))
    if L < 1e-5:
        return dist_grid
    tx, ty = dx / L, dy / L
    nx, ny = -ty, tx
    rx = ux - ax
    ry = uy - ay
    u = (rx * tx + ry * ty) / L  # 0..1 along blade
    v = (rx * nx + ry * ny) / max(width, 1e-5)  # -1..1 across blade
    # Smooth botanical profile vs crisp 45/90 stepped diamond-chamfer profile
    u_cl = np.clip(u, 0.0, 1.0)
    w_org = np.sin(np.pi * np.power(u_cl, 0.78))
    w_dig = np.minimum(np.minimum(u_cl * 3.0, (1.0 - u_cl) * 2.1), 0.92)
    w_prof = (1.0 - digital) * w_org + digital * w_dig
    # Signed distance approx in UV units
    d_lat = (np.abs(v) - w_prof) * width
    d_end = np.maximum(-u * L, (u - 1.0) * L)
    d = np.maximum(d_lat, d_end)
    return np.minimum(dist_grid, d)


def build_frond_atlas(digital: float, seed: int) -> tuple[np.ndarray, np.ndarray]:
    """Generate a crisp 1024x1024 2x2 atlas of 4 digital-organic fractal frond cards:
      sdf_rgba: R=SDF (0.5=edge), G=midrib+spiral tip glow, B=blade thickness, A=base-to-tip gradient
      nrm_rgb:  tangent-space normal map matching blade curvature & raised midribs
    Runs in ~0.45 s in vectorized NumPy!
    """
    tile = 512
    atlas_sdf = np.zeros((tile * 2, tile * 2, 4), dtype=np.float32)
    atlas_nrm = np.zeros((tile * 2, tile * 2, 3), dtype=np.float32)
    u1 = np.linspace(0.0, 1.0, tile, dtype=np.float32)
    ux, uy = np.meshgrid(u1, 1.0 - u1, indexing="xy")  # uy=0 at base (bottom), 1 at tip (top)

    # 4 complementary variants: (name, curl_turns, curve_bias, n_pairs, fan_mode)
    variants = [
        (0, 0, 1.15,  0.10, 10, False),  # mature graceful curled fiddlehead frond
        (0, 1, 0.75, -0.14, 11, False),  # asymmetric sweeping tall frond
        (1, 0, 1.85,  0.18,  6, False),  # tight unfurling young crozier
        (1, 1, 0.45,  0.00,  8, True),   # radiant feather-star / radiolarian fan
    ]

    for row, col, curl_turns, curve_bias, n_pairs, fan_mode in variants:
        d_blade = np.full((tile, tile), 1.0, dtype=np.float32)
        d_vein = np.full((tile, tile), 1.0, dtype=np.float32)

        # Build graceful rachis spline ending in a friendly logarithmic spiral fiddlehead
        n_seg = 28
        ts = np.linspace(0.0, 1.0, n_seg)
        pts = []
        x, y = 0.50, 0.04
        ang = np.pi * 0.5 + curve_bias * 0.35
        ds = 0.030 if not fan_mode else 0.028
        for i, t in enumerate(ts):
            pts.append((x, y, t, ang))
            if t < 0.68:
                ang += curve_bias * 0.065
            else:
                u_c = (t - 0.68) / 0.32
                ang += (1.0 if curve_bias >= 0 else -1.0) * (0.28 + 0.55 * u_c) * curl_turns
                ds *= 0.935
            x += float(np.cos(ang)) * ds
            y += float(np.sin(ang)) * ds
            x = float(np.clip(x, 0.14, 0.86))
            y = float(np.clip(y, 0.04, 0.94))

        # Draw tapered rachis stem (glows gently!)
        for i in range(len(pts) - 1):
            x0, y0, t0_, _ = pts[i]
            x1, y1, t1_, _ = pts[i + 1]
            r0 = 0.011 * (1.0 - 0.55 * t0_) + 0.0025
            r1 = 0.011 * (1.0 - 0.55 * t1_) + 0.0025
            d_blade = _draw_capsule(d_blade, ux, uy, (x0, y0), (x1, y1), r0, r1)
            d_vein = _draw_capsule(d_vein, ux, uy, (x0, y0), (x1, y1), r0 * 0.85, r1 * 0.85)

        # Branching pinnae at clean 45-degree angles (blended with organic curve) + recursive sub-leaflets!
        branch_ang = np.radians(58.0 * (1.0 - digital) + 45.0 * digital)
        idxs = np.linspace(3, int(len(pts) * (0.76 if not fan_mode else 0.86)), n_pairs).astype(int)
        for pi_k, idx_r in enumerate(idxs):
            bx, by, tr, tang = pts[idx_r]
            env = float(np.sin(np.pi * np.clip((tr - 0.08) / 0.78, 0.02, 0.98)) ** 0.75)
            plen = (0.31 if fan_mode else 0.27) * env * (1.0 + 0.08 * np.sin(pi_k * 2.1 + seed))
            if plen < 0.035:
                continue
            for side in (-1.0, 1.0):
                pa = tang + side * branch_ang
                # Mid-joint with subtle 45-degree chamfer bend for unmistakable computational-botanical feel
                px1 = bx + float(np.cos(pa)) * (plen * 0.52)
                py1 = by + float(np.sin(pa)) * (plen * 0.52)
                pa2 = pa - side * (0.14 * (1.0 - digital) + 0.04 * digital)
                px2 = px1 + float(np.cos(pa2)) * (plen * 0.48)
                py2 = py1 + float(np.sin(pa2)) * (plen * 0.48)
                d_vein = _draw_capsule(d_vein, ux, uy, (bx, by), (px1, py1), 0.0042, 0.0028)
                d_vein = _draw_capsule(d_vein, ux, uy, (px1, py1), (px2, py2), 0.0028, 0.0018)
                d_blade = _draw_capsule(d_blade, ux, uy, (bx, by), (px1, py1), 0.0052, 0.0036)
                d_blade = _draw_capsule(d_blade, ux, uy, (px1, py1), (px2, py2), 0.0036, 0.0024)

                # Sub-pinnae leaflets along each pinna (branching at 45 deg!)
                n_sub = 4 if plen > 0.14 else 3
                for sj in range(n_sub):
                    sf = (sj + 0.55) / (n_sub + 0.35)
                    sx = bx + (px1 - bx) * min(sf * 1.9, 1.0) + (px2 - px1) * max(sf * 1.9 - 1.0, 0.0)
                    sy = by + (py1 - by) * min(sf * 1.9, 1.0) + (py2 - py1) * max(sf * 1.9 - 1.0, 0.0)
                    slen = plen * (0.38 - 0.16 * sf)
                    s_w = slen * (0.34 - 0.06 * digital)
                    for sub_s in (-1.0, 1.0):
                        sa = (pa if sf < 0.5 else pa2) + sub_s * np.radians(45.0)
                        ex = sx + float(np.cos(sa)) * slen
                        ey = sy + float(np.sin(sa)) * slen
                        d_blade = _draw_chamfer_leaf(d_blade, ux, uy, (sx, sy), (ex, ey), s_w, digital)
                # Tip leaflet
                tx_e = px2 + float(np.cos(pa2)) * (plen * 0.24)
                ty_e = py2 + float(np.sin(pa2)) * (plen * 0.24)
                d_blade = _draw_chamfer_leaf(d_blade, ux, uy, (px2, py2), (tx_e, ty_e), plen * 0.075, digital)

        # Convert signed distance (negative inside) to [0..1] SDF with 0.5 = boundary
        sdf = np.clip(0.5 - d_blade / 0.042, 0.0, 1.0)
        # Delicate internal glow: crisp thin luminous midrib + gentle curled fiddlehead tip (let translucent blade take film light!)
        vein_g = np.clip(1.0 - np.maximum(d_vein, 0.0) / 0.0055, 0.0, 1.0) ** 2.1
        tip_glow = np.clip((uy - 0.66) / 0.30, 0.0, 1.0) ** 1.6 * (sdf > 0.49)
        glow_m = np.clip(vein_g * 0.72 + tip_glow * 0.40 + np.clip(sdf - 0.58, 0.0, 0.42) * 0.14, 0.0, 1.0)
        thick = np.clip((sdf - 0.46) / 0.45, 0.0, 1.0)
        thick = np.sqrt(thick) * 0.72 + vein_g * 0.28
        grad = np.clip(uy * 1.05, 0.0, 1.0)

        # Tangent-space normal from smooth blade thickness
        th_sm = ndimage.gaussian_filter(thick, sigma=1.1)
        gx = (np.roll(th_sm, -1, axis=1) - np.roll(th_sm, 1, axis=1)) * 4.5
        gy = (np.roll(th_sm, -1, axis=0) - np.roll(th_sm, 1, axis=0)) * 4.5
        nrm = np.stack([-gx, gy, np.ones_like(th_sm)], axis=-1)
        nrm /= np.linalg.norm(nrm, axis=-1, keepdims=True)

        y0, x0 = row * tile, col * tile
        atlas_sdf[y0:y0 + tile, x0:x0 + tile] = np.stack([sdf, glow_m, thick, grad], axis=-1)
        atlas_nrm[y0:y0 + tile, x0:x0 + tile] = nrm * 0.5 + 0.5

    sdf_u8 = np.clip(atlas_sdf * 255.0 + 0.5, 0, 255).astype(np.uint8)
    nrm_u8 = np.clip(atlas_nrm * 255.0 + 0.5, 0, 255).astype(np.uint8)
    return sdf_u8, nrm_u8


def build_fronds_stage(rock: dict, params: dict) -> dict:
    """Place curved 3D SDF frond cards in deep diagonal rock crevices across both walls & vault."""
    rng = np.random.default_rng(int(params["frond_seed"]) + 37)
    P = rock["P"]
    n_hi = rock["n_hi"]
    ao = rock["ao"]
    curv = rock["curv"]

    sdf_u8, nrm_u8 = build_frond_atlas(float(params["frond_digital"]), int(params["frond_seed"]))

    # Find deep diagonal rock crevices on both walls & vault (low AO + concave curvature, clear of screen bezel & floor)
    crev_m = (
        (P[:, 2] > -4.35) & (P[:, 2] < 5.65)
        & (P[:, 1] > 0.38) & (P[:, 1] < 4.25)
        & (ao < 0.56) & (curv < 0.51)
    )
    cidx = np.nonzero(crev_m)[0]
    n_cl = int(params["frond_clusters"])
    fscale = float(params["frond_scale"])

    # Prioritize balanced left/right walls + hero clusters right in view of seat & close-up cameras
    sub = rng.choice(cidx, size=min(len(cidx), 24000), replace=False) if len(cidx) > 0 else np.array([], np.int32)
    hero = sub[(P[sub, 0] < -2.3) & (P[sub, 2] > -3.2) & (P[sub, 2] < 0.6) & (P[sub, 1] > 0.95) & (P[sub, 1] < 2.65)]
    right_w = sub[(P[sub, 0] > 2.0) & (P[sub, 2] > -3.8) & (P[sub, 2] < 3.5)]
    order = np.concatenate([hero[:300], right_w[:300], sub]) if len(sub) else sub

    centres = []
    for ci in order:
        pt = P[ci]
        if all(np.linalg.norm(pt - P[j]) > 0.78 for j in centres):
            centres.append(ci)
            if len(centres) >= n_cl:
                break

    pos_list, nrm_list, uv_list, idx_list = [], [], [], []
    emit_pos, emit_nrm = [], []
    v_off = 0
    # Curved 3x5 ribbon card per frond (16 tris each!)
    nu, nv = 3, 5
    u_lin = np.linspace(-0.5, 0.5, nu, dtype=np.float32)
    v_lin = np.linspace(0.0, 1.0, nv, dtype=np.float32)
    uu_c, vv_c = np.meshgrid(u_lin, v_lin, indexing="xy")

    card_tris = []
    for j in range(nv - 1):
        for i in range(nu - 1):
            a = j * nu + i
            b = a + 1
            c = a + nu + 1
            d = a + nu
            card_tris.append([a, b, c])
            card_tris.append([a, c, d])
    card_tris_arr = np.asarray(card_tris, dtype=np.int32)

    for ci in centres:
        c_p = P[ci]
        c_n = n_hi[ci]
        # Construct local crevice basis pointing cleanly into the room
        room_dir = np.array([0.0, 1.6, c_p[2] * 0.3], np.float32) - c_p
        room_dir /= max(float(np.linalg.norm(room_dir)), 1e-6)
        out_n = c_n * 0.65 + room_dir * 0.35
        out_n /= max(float(np.linalg.norm(out_n)), 1e-6)
        up_ref = np.array([0.0, 1.0, 0.0], np.float32)
        side_a = np.cross(up_ref, out_n)
        if np.linalg.norm(side_a) < 0.15:
            side_a = np.cross(np.array([0.0, 0.0, 1.0], np.float32), out_n)
        side_a /= max(float(np.linalg.norm(side_a)), 1e-6)
        up_a = np.cross(out_n, side_a)

        n_fronds = int(rng.integers(4, 8))
        for fi in range(n_fronds):
            # Fan rosette angles around crevice seam
            az = (fi / max(n_fronds, 1)) * 2.0 * np.pi + rng.uniform(-0.35, 0.35)
            tilt = rng.uniform(0.32, 0.82)
            # Spine direction rises outward & arches gently
            sdir = out_n * np.cos(tilt) + (side_a * np.cos(az) + up_a * np.sin(az)) * np.sin(tilt)
            sdir /= max(float(np.linalg.norm(sdir)), 1e-6)
            lat = np.cross(sdir, out_n)
            if np.linalg.norm(lat) < 0.15:
                lat = side_a
            lat /= max(float(np.linalg.norm(lat)), 1e-6)
            cnrm = np.cross(lat, sdir)
            cnrm /= max(float(np.linalg.norm(cnrm)), 1e-6)

            L = rng.uniform(0.24, 0.56) * fscale
            W = L * rng.uniform(0.62, 0.84)
            arch = rng.uniform(0.06, 0.16) * L
            cup = rng.uniform(0.03, 0.08) * W

            root_p = c_p + out_n * 0.008 + side_a * rng.uniform(-0.05, 0.05) + up_a * rng.uniform(-0.05, 0.05)
            # Arch outward then gently droop/curl along v
            vp = (
                root_p[None, None, :]
                + sdir[None, None, :] * (vv_c * L)[:, :, None]
                + lat[None, None, :] * (uu_c * W)[:, :, None]
                + cnrm[None, None, :] * (arch * np.sin(np.pi * vv_c) - cup * (uu_c * 2.0) ** 2)[:, :, None]
            )
            # Smooth card normals
            dv = np.gradient(vp, axis=0)
            du = np.gradient(vp, axis=1)
            vn = np.cross(du, dv)
            vn /= np.maximum(np.linalg.norm(vn, axis=-1, keepdims=True), 1e-8)

            # Pick one of 4 quadrants in the 2x2 SDF atlas
            q_id = int(rng.integers(0, 4))
            qr, qc = q_id // 2, q_id % 2
            u_card = qc * 0.5 + (uu_c + 0.5) * 0.48 + 0.01
            v_card = qr * 0.5 + (1.0 - vv_c) * 0.48 + 0.01

            pos_list.append(vp.reshape(-1, 3).astype(np.float32))
            nrm_list.append(vn.reshape(-1, 3).astype(np.float32))
            uv_list.append(np.stack([u_card.ravel(), v_card.ravel()], axis=-1).astype(np.float32))
            idx_list.append(card_tris_arr + v_off)
            v_off += nu * nv

            # Sample 3 bounce-light emitters along each frond
            for vf in (0.30, 0.65, 0.92):
                ep = root_p + sdir * (vf * L) + cnrm * (arch * np.sin(np.pi * vf))
                emit_pos.append(ep)
                emit_nrm.append(out_n)

    if not pos_list:
        pos = np.zeros((3, 3), np.float32)
        nrm = np.array([[0, 1, 0]] * 3, np.float32)
        uv = np.zeros((3, 2), np.float32)
        idx = np.array([[0, 1, 2]], np.int32)
    else:
        pos = np.concatenate(pos_list, axis=0)
        nrm = np.concatenate(nrm_list, axis=0)
        uv = np.concatenate(uv_list, axis=0)
        idx = np.concatenate(idx_list, axis=0)

    print(f"  built {len(centres)} frond clusters ({len(pos_list)} SDF cards, {len(idx)} tris)")
    return dict(
        pos=pos, nrm=nrm, uv=uv, idx=idx,
        sdf_u8=sdf_u8, nrm_u8=nrm_u8,
        emit_pos=np.asarray(emit_pos, np.float32) if emit_pos else np.zeros((0, 3), np.float32),
        emit_nrm=np.asarray(emit_nrm, np.float32) if emit_nrm else np.zeros((0, 3), np.float32),
        hero_pos=P[centres[0]].astype(np.float32) if centres else np.array([-3.3, 1.7, -1.2], np.float32),
        hero_nrm=n_hi[centres[0]].astype(np.float32) if centres else np.array([1.0, 0.0, 0.0], np.float32),
    )


# -------------------------------------------------------------------------------------------------
# 4. BAFFLES STAGE: Solid Non-Porous Shelf-Coral / Bracket-Mushroom Acoustic Baffles (ZERO holes!)

def build_baffle_textures(seed: int) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Generate 1024x1024 solid non-porous matte mineral-ivory baffle textures:
      v in [0.0, 0.5): TOP surface — concentric stepped growth terraces, subtle matte stone-bone grain.
      v in [0.5, 1.0]: UNDERSIDE — crisp linear radial knife-edged mushroom-gill acoustic flutes + warm cove root mask.
      u in [0.0, 1.0]: angular coordinate around shelf fan (-pi/2..+pi/2).
    """
    res = 1024
    rng = np.random.default_rng(seed + 71)
    u = np.linspace(0.0, 1.0, res, dtype=np.float32)
    v = np.linspace(0.0, 1.0, res, dtype=np.float32)
    uu, vv = np.meshgrid(u, v, indexing="xy")

    is_bot = vv >= 0.5
    # Local radial coordinate r in [0=root, 1=outer rim] for top and bottom halves
    r_top = np.clip(vv * 2.0, 0.0, 1.0)
    r_bot = np.clip((vv - 0.5) * 2.0, 0.0, 1.0)

    # Fine mineral grain (strictly matte solid surface, zero holes!)
    fx = np.fft.fftfreq(res) * res
    kx, ky = np.meshgrid(fx, fx, indexing="xy")
    kr = np.hypot(kx, ky)
    amp = np.where((kr >= 6.0) & (kr <= 140.0), np.maximum(kr, 1.0) ** -1.45, 0.0)
    ph = rng.uniform(0.0, 2.0 * np.pi, (res, res))
    gr = np.fft.ifft2(amp * (np.cos(ph) + 1j * np.sin(ph))).real.astype(np.float32)
    gr = (gr - gr.mean()) / max(gr.std(), 1e-6)

    # TOP: concentric topographic growth terraces (6-8 clean stepped rings)
    ring_sc = r_top * 7.5 + 0.06 * np.sin(uu * 2.0 * np.pi * 3.0) + 0.03 * gr
    rf = ring_sc - np.floor(ring_sc)
    riser = np.clip(rf / 0.22, 0.0, 1.0)
    riser = riser * riser * (3.0 - 2.0 * riser)
    h_top = (np.floor(ring_sc) + riser) / 8.0 + 0.015 * gr
    ao_top = np.clip(0.84 + 0.16 * riser - 0.10 * (1.0 - r_top) ** 2, 0.62, 1.0)
    alb_top = np.stack([
        0.64 + 0.14 * r_top + 0.07 * riser + 0.02 * gr,
        0.61 + 0.13 * r_top + 0.06 * riser + 0.02 * gr,
        0.55 + 0.11 * r_top + 0.05 * riser + 0.02 * gr,
    ], axis=-1)

    # BOTTOM: crisp regular radial knife-edged mushroom-gill acoustic flutes (strictly linear ribs, zero holes!)
    g1 = np.abs(np.sin(uu * np.pi * 42.0 + 0.025 * gr))
    g2 = np.abs(np.sin(uu * np.pi * 84.0 + 0.03 * gr))
    g_mix = np.clip((r_bot - 0.35) / 0.25, 0.0, 1.0)
    gill_rib = np.maximum(1.0 - g1 ** 0.55, (1.0 - g2 ** 0.55) * 0.70 * g_mix)
    gill_env = np.clip(r_bot / 0.12, 0.0, 1.0) * np.clip((1.0 - r_bot) / 0.08, 0.0, 1.0)
    h_bot = gill_rib * gill_env * 0.55 + 0.012 * gr
    ao_bot = np.clip(0.48 + 0.52 * (1.0 - gill_env * 0.70 + gill_rib * gill_env * 0.70), 0.38, 1.0)
    alb_bot = np.stack([
        0.58 + 0.12 * gill_rib + 0.08 * (1.0 - r_bot),
        0.55 + 0.11 * gill_rib + 0.06 * (1.0 - r_bot),
        0.48 + 0.09 * gill_rib + 0.04 * (1.0 - r_bot),
    ], axis=-1)

    # Smooth exponential warm cove root glow (soft architectural gradient along gill underside, zero hard edge!)
    cove_mask = np.where(
        is_bot,
        np.exp(-((r_bot / 0.52) ** 1.8)) * (0.48 + 0.52 * (1.0 - gill_rib * 0.45)),
        0.0,
    )

    h = np.where(is_bot, h_bot, h_top).astype(np.float32)
    ao = np.where(is_bot, ao_bot, ao_top).astype(np.float32)
    rough = np.where(is_bot, 0.86 - 0.06 * gill_rib, 0.78 - 0.06 * riser + 0.04 * np.abs(gr)).astype(np.float32)
    alb = np.where(is_bot[:, :, None], alb_bot, alb_top).astype(np.float32)

    # Separate XY gradients on top & bottom halves so the seam at v=0.5 never bleeds
    gx = (np.roll(h, -1, axis=1) - np.roll(h, 1, axis=1)) * 0.5
    gy = np.zeros_like(h)
    half = res // 2
    gy[:half] = np.gradient(h[:half], axis=0)
    gy[half:] = np.gradient(h[half:], axis=0)
    stren = np.where(is_bot, 14.0, 9.0)
    nrm = np.stack([-gx * stren, gy * stren, np.ones_like(h)], axis=-1)
    nrm /= np.linalg.norm(nrm, axis=-1, keepdims=True)

    alb_u8 = np.clip(np.clip(alb, 0.0, 1.0) ** (1.0 / 2.2) * 255.0 + 0.5, 0, 255).astype(np.uint8)
    nrm_u8 = np.clip((nrm * 0.5 + 0.5) * 255.0 + 0.5, 0, 255).astype(np.uint8)
    orm_u8 = np.clip(np.stack([ao, np.clip(rough, 0.6, 0.96), cove_mask], axis=-1) * 255.0 + 0.5, 0, 255).astype(np.uint8)
    return alb_u8, nrm_u8, orm_u8


def _make_single_shelf_mesh(width: float, depth: float, thick: float, chamfer: float,
                            ruffle_amp: float, phase: float) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """Build one solid cantilevered bracket-mushroom shelf in local space:
      +Z = outward into room, +Y = up, X = horizontal span.
    Coarse 45/90-degree chamfered contour envelope blended with smooth ruffled bracket curves,
    with a thick rounded solid rim lip and broad rooted stalk (zero paper-thin edges, zero sharp V-point).
    """
    nt = 24
    nr = 8
    thetas = np.linspace(-0.46 * np.pi, 0.46 * np.pi, nt, dtype=np.float32)
    rs = np.linspace(0.0, 1.0, nr, dtype=np.float32)

    ct = np.cos(thetas)
    st = np.sin(thetas)
    r_org = 0.86 + 0.14 * np.cos(2.0 * thetas) + ruffle_amp * np.sin(5.0 * thetas + phase) + 0.45 * ruffle_amp * np.cos(9.0 * thetas - phase)
    p_exp = 6.0
    oct_norm = (
        np.abs(ct) ** p_exp
        + np.abs(st) ** p_exp
        + (np.abs(ct + st) * 0.70710678) ** p_exp
        + (np.abs(ct - st) * 0.70710678) ** p_exp
    ) ** (1.0 / p_exp)
    r_oct = 0.96 / np.maximum(oct_norm, 0.5)
    r_env = ((1.0 - chamfer) * r_org + chamfer * (r_oct + 0.40 * ruffle_amp * np.sin(5.0 * thetas + phase))).astype(np.float32)
    y_wave = (0.042 * depth * np.sin(4.0 * thetas + phase) + 0.022 * depth * np.cos(7.0 * thetas - phase * 1.3)).astype(np.float32)

    # Full closed cross-section: top (0..nr-1) wraps smoothly around a rounded rim lip into bottom (nr..2*nr-1)
    # Using a broad semi-elliptical root (root_w = 0.28 * width) so underside never collapses to a sharp V-cone!
    root_w = 0.28 * width

    def build_surface(is_bottom: bool):
        P_grid = np.zeros((nr, nt, 3), dtype=np.float32)
        UV_grid = np.zeros((nr, nt, 2), dtype=np.float32)
        for ri, r in enumerate(rs):
            rad_x = root_w * (1.0 - r) + (0.5 * width * r_env) * r
            rad_z = depth * r * r_env
            x = rad_x * st
            z = -0.07 * (1.0 - r) + rad_z * ct
            # Thick rounded rim lip profile (rim thickness stays ~0.65 * thick right up to r=0.92, rolls smoothly at r=1.0)
            lip_bulge = np.sqrt(np.maximum(1.0 - np.clip((r - 0.84) / 0.16, 0.0, 1.0) ** 2, 0.0))
            if not is_bottom:
                step_r = r * 4.0
                terr = 0.004 * np.sin(step_r * 2.0 * np.pi) * r
                y = thick * (0.45 + 0.65 * (1.0 - 0.45 * r ** 1.4)) * (0.35 + 0.65 * lip_bulge) + y_wave * (r ** 1.4) + terr
                if ri == nr - 1:
                    y = y_wave  # clean mid-rim weld
                v_uv = 0.02 + 0.46 * r
            else:
                # Smoothly arched bracket-mushroom gill belly tapering into the broad root stalk
                stalk = -thick * (2.2 * (1.0 - r) ** 1.7 + 0.55 * lip_bulge)
                y = stalk + y_wave * (r ** 1.4)
                if ri == nr - 1:
                    y = y_wave  # weld cleanly at rounded outer rim lip!
                v_uv = 0.52 + 0.46 * r
            P_grid[ri, :, 0] = x
            P_grid[ri, :, 1] = y
            P_grid[ri, :, 2] = z
            UV_grid[ri, :, 0] = np.linspace(0.02, 0.98, nt)
            UV_grid[ri, :, 1] = v_uv

        tris = []
        for ri in range(nr - 1):
            for ti in range(nt - 1):
                a = ri * nt + ti
                b = a + 1
                c = a + nt + 1
                d = a + nt
                if not is_bottom:
                    tris.append([a, c, b])
                    tris.append([a, d, c])
                else:
                    tris.append([a, b, c])
                    tris.append([a, c, d])
        pts = P_grid.reshape(-1, 3)
        uvs = UV_grid.reshape(-1, 2)
        idx = np.asarray(tris, dtype=np.int32)
        tri_v = pts[idx]
        fn = np.cross(tri_v[:, 1] - tri_v[:, 0], tri_v[:, 2] - tri_v[:, 0])
        vn = np.zeros_like(pts)
        for k in range(3):
            np.add.at(vn, idx[:, k], fn)
        vn /= np.maximum(np.linalg.norm(vn, axis=1, keepdims=True), 1e-8)
        return pts, vn, uvs, idx

    tp, tn, tuv, ti = build_surface(False)
    bp, bn, buv, bi = build_surface(True)
    pos = np.concatenate([tp, bp], axis=0)
    nrm = np.concatenate([tn, bn], axis=0)
    uv = np.concatenate([tuv, buv], axis=0)
    idx = np.concatenate([ti, bi + len(tp)], axis=0)
    return pos, nrm, uv, idx


def build_baffles_stage(rock: dict, params: dict) -> dict:
    """Place stacked clusters of solid non-porous acoustic shelf-coral baffles along upper diagonal wall/vault seams."""
    rng = np.random.default_rng(int(params["baffle_seed"]) + 53)
    P = rock["P"]
    n_hi = rock["n_hi"]
    ao = rock["ao"]
    bed_n = rock["bed_normal"]

    alb_u8, nrm_u8, orm_u8 = build_baffle_textures(int(params["baffle_seed"]))

    # Upper side walls & vault diagonal seams (y in [2.1, 3.85], clear of front screen z > -4.0)
    up_m = (
        (P[:, 2] > -4.05) & (P[:, 2] < 5.20)
        & (P[:, 1] > 2.05) & (P[:, 1] < 3.85)
        & (np.abs(P[:, 0]) > 2.25)
        & (ao < 0.72)
    )
    uidx = np.nonzero(up_m)[0]
    n_cl = int(params["baffle_clusters"])
    overhang = float(params["baffle_overhang"])
    chamfer = float(params["baffle_chamfer"])
    avg_tiers = int(params["baffle_tiers"])

    sub = rng.choice(uidx, size=min(len(uidx), 18000), replace=False) if len(uidx) > 0 else np.array([], np.int32)
    # Balance left and right upper walls + guarantee a hero cluster visible from the seat & upward close-up!
    left_hero = sub[(P[sub, 0] < -2.6) & (P[sub, 2] > -3.4) & (P[sub, 2] < -0.4) & (P[sub, 1] > 2.25) & (P[sub, 1] < 3.15)]
    right_hero = sub[(P[sub, 0] > 2.6) & (P[sub, 2] > -3.4) & (P[sub, 2] < -0.2) & (P[sub, 1] > 2.25) & (P[sub, 1] < 3.15)]
    order = np.concatenate([left_hero[:200], right_hero[:200], sub]) if len(sub) else sub

    centres = []
    for ci in order:
        pt = P[ci]
        if all(np.linalg.norm(pt - P[j]) > 1.35 for j in centres):
            centres.append(ci)
            if len(centres) >= n_cl:
                break

    pos_list, nrm_list, uv_list, idx_list = [], [], [], []
    emit_pos, emit_nrm = [], []
    v_off = 0

    # Tangent along diagonal bedding strike on walls so stacked shelves cascade slightly along the diagonal seam!
    for ci in centres:
        cp = P[ci]
        # Horizontal inward direction toward room centerline
        in_dir = np.array([-cp[0], 0.0, 0.0], np.float32)
        in_dir /= max(float(np.linalg.norm(in_dir)), 1e-6)
        # Slightly align with local rock normal horizontally
        cn_h = np.array([n_hi[ci, 0], 0.0, n_hi[ci, 2]], np.float32)
        if np.linalg.norm(cn_h) > 0.2:
            cn_h /= float(np.linalg.norm(cn_h))
            fwd = in_dir * 0.65 + cn_h * 0.35
            fwd /= max(float(np.linalg.norm(fwd)), 1e-6)
        else:
            fwd = in_dir
        up = np.array([0.0, 1.0, 0.0], np.float32)
        right = np.cross(up, fwd)
        right /= max(float(np.linalg.norm(right)), 1e-6)
        basis = np.column_stack([right, up, fwd]).astype(np.float32)

        # Diagonal cascade vector following the dipping rock strata along the wall
        diag_step = np.cross(bed_n, fwd)
        diag_step /= max(float(np.linalg.norm(diag_step)), 1e-6)
        if diag_step[1] < 0:
            diag_step = -diag_step

        n_shelves = max(3, int(round(avg_tiers * rng.uniform(0.8, 1.25))))
        for si in range(n_shelves):
            u_s = (si / max(n_shelves - 1, 1)) * 2.0 - 1.0  # -1..+1 bottom to top
            # Bell-shaped cluster silhouette (widest shelves in middle, smaller at top & bottom like Dir B & Close-up #3!)
            bell = float(np.exp(-1.55 * u_s * u_s))
            w = overhang * (0.65 + 1.15 * bell) * rng.uniform(0.88, 1.15)
            d = overhang * (0.42 + 0.62 * bell) * rng.uniform(0.88, 1.12)
            th = 0.022 + 0.016 * bell

            sp_l, sn_l, suv_l, si_l = _make_single_shelf_mesh(
                width=w, depth=d, thick=th, chamfer=chamfer,
                ruffle_amp=float(rng.uniform(0.05, 0.11)),
                phase=float(rng.uniform(0.0, 6.28)),
            )
            # Gentle yaw/pitch scatter so cluster feels organically grown along the diagonal fracture
            yaw = float(rng.uniform(-0.22, 0.22))
            pitch = float(rng.uniform(-0.06, 0.09))
            cy, sy = np.cos(yaw), np.sin(yaw)
            cp_, sp_ = np.cos(pitch), np.sin(pitch)
            R_loc = np.array([
                [cy, 0, sy],
                [sy * sp_, cp_, -cy * sp_],
                [-sy * cp_, sp_, cy * cp_],
            ], np.float32)
            R_w = basis @ R_loc

            # Stack shelves vertically + slight diagonal offset along seam
            y_off = u_s * (0.115 * n_shelves * 0.5)
            z_off = u_s * 0.18 * (1.0 if cp[0] < 0 else -1.0) + rng.uniform(-0.07, 0.07)
            origin = cp + np.array([0.0, y_off, 0.0], np.float32) + right * z_off + fwd * (-0.02)

            wp = sp_l @ R_w.T + origin[None, :]
            wn = sn_l @ R_w.T
            wn /= np.maximum(np.linalg.norm(wn, axis=1, keepdims=True), 1e-8)

            pos_list.append(wp.astype(np.float32))
            nrm_list.append(wn.astype(np.float32))
            uv_list.append(suv_l.astype(np.float32))
            idx_list.append(si_l + v_off)
            v_off += len(wp)

            # Warm cove bounce emitters tucked underneath the shelf root!
            if bell > 0.35:
                for ef in (-0.25, 0.0, 0.25):
                    ep = origin + right * (ef * w) + fwd * (0.28 * d) - up * (0.045 + th)
                    emit_pos.append(ep)
                    emit_nrm.append(-up * 0.7 + fwd * 0.3)

    if not pos_list:
        pos = np.zeros((3, 3), np.float32)
        nrm = np.array([[0, 1, 0]] * 3, np.float32)
        uv = np.zeros((3, 2), np.float32)
        idx = np.array([[0, 1, 2]], np.int32)
    else:
        pos = np.concatenate(pos_list, axis=0)
        nrm = np.concatenate(nrm_list, axis=0)
        uv = np.concatenate(uv_list, axis=0)
        idx = np.concatenate(idx_list, axis=0)

    print(f"  built {len(centres)} acoustic coral-baffle clusters ({len(pos_list)} solid shelves, {len(idx)} tris)")
    return dict(
        pos=pos, nrm=nrm, uv=uv, idx=idx,
        alb_u8=alb_u8, nrm_u8=nrm_u8, orm_u8=orm_u8,
        emit_pos=np.asarray(emit_pos, np.float32) if emit_pos else np.zeros((0, 3), np.float32),
        emit_nrm=np.asarray(emit_nrm, np.float32) if emit_nrm else np.zeros((0, 3), np.float32),
        hero_pos=P[centres[0]].astype(np.float32) if centres else np.array([-3.2, 2.6, -1.8], np.float32),
    )


# -------------------------------------------------------------------------------------------------
# 5. DUAL-CHANNEL BAKED BOUNCE (R=warm baffle cove, G=cool frond crevice, B=lichen subtle fill)

def _bake_scalar_bounce(P: np.ndarray, n_hi: np.ndarray, ao: np.ndarray,
                        emit_pos: np.ndarray, emit_nrm: np.ndarray,
                        radius: float, soft: float, gain: float) -> np.ndarray:
    if len(emit_pos) == 0:
        return np.zeros(len(P), dtype=np.float32)
    et = cKDTree(emit_pos)
    out = np.zeros(len(P), dtype=np.float32)
    ch = 60000
    for s in range(0, len(P), ch):
        tp = P[s:s + ch]
        tn = n_hi[s:s + ch]
        tt = cKDTree(tp)
        sm = tt.sparse_distance_matrix(et, radius, output_type="ndarray")
        if len(sm) == 0:
            continue
        i, j, d = sm["i"], sm["j"], sm["v"]
        v = emit_pos[j] - tp[i]
        dd = np.maximum(d, 1e-5)[:, None]
        dirv = v / dd
        ct = np.clip(np.sum(dirv * tn[i], axis=1) * 0.85 + 0.15, 0.0, 1.0)
        win = np.clip(1.0 - (d / radius) ** 2, 0.0, 1.0) ** 2
        w = ct * win / (d * d + soft * soft)
        out[s:s + ch] = np.bincount(i, weights=w, minlength=len(tp)).astype(np.float32)
    out *= (0.45 + 0.55 * ao) * gain
    if np.any(out > 0):
        ref = float(np.percentile(out[out > 0], 99.5))
        out = 1.0 - np.exp(-out / max(ref, 1e-6) * 1.4)
    return np.clip(out, 0.0, 1.0)


def build_workbench_glb(params: dict, out_dir: Path, n_workers: int = 6) -> dict:
    t0 = time.time()
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")

    # 1. Rock (cached by rock params)
    rock = build_rock_stage(params, out_dir, n_workers=n_workers)
    t_rock = time.time() - t0

    # 2. Digital-Organic Lichen (cached organic tile + fast coarse 45/90 colony mask)
    lichen_tile_u8 = build_lichen_tile(int(params["lichen_seed"]), out_dir)
    lichen_mask_u8, lichen_b = build_lichen_mask(rock, params)

    # 3. Digital-Organic Fractal Fronds (SDF cards in deep diagonal crevices)
    fronds = build_fronds_stage(rock, params)

    # 4. Solid Non-Porous Acoustic Shelf-Coral Baffles (upper walls & vault)
    baffles = build_baffles_stage(rock, params)

    # 5. Dual-channel independently dimmable baked bounce onto rock UV1!
    #    R = warm baffle cove underglow, G = cool frond crevice glow, B = lichen subtle fill
    P, n_hi, ao = rock["P"], rock["n_hi"], rock["ao"]
    ys, xs = rock["ys"], rock["xs"]
    res = int(rock["res"][0])
    b_warm = _bake_scalar_bounce(P, n_hi, ao, baffles["emit_pos"], baffles["emit_nrm"], radius=1.55, soft=0.14, gain=1.0)
    b_frond = _bake_scalar_bounce(P, n_hi, ao, fronds["emit_pos"], fronds["emit_nrm"], radius=0.85, soft=0.08, gain=1.0)
    mask_bool = np.zeros((res, res), dtype=bool)
    mask_bool[ys, xs] = True
    emis_img = np.zeros((res, res, 3), dtype=np.float32)
    emis_img[ys, xs, 0] = b_warm
    emis_img[ys, xs, 1] = b_frond
    emis_img[ys, xs, 2] = lichen_b * 0.5
    emis_u8 = np.clip(rb.dilate_uv_image(emis_img, mask_bool, radius_px=10) * 255.0 + 0.5, 0, 255).astype(np.uint8)

    # 6. Floor (satin-matte 60 cm bevelled dark granite tiles)
    fl_tile = float(params["floor_tile_m"])
    fl_alb, fl_nrm, fl_orm, period = make_tile_floor(seed=int(params["rock_seed"]) + 7, res=1024, tile=fl_tile, n_tiles=3, grout=0.008)
    # Apply requested floor roughness baseline
    r_target = float(params["floor_roughness"])
    fl_orm = fl_orm.copy()
    r_cur = fl_orm[:, :, 1].astype(np.float32) / 255.0
    r_adj = np.clip(r_cur + (r_target - 0.52), 0.12, 0.96)
    fl_orm[:, :, 1] = np.clip(r_adj * 255.0 + 0.5, 0, 255).astype(np.uint8)

    # 7. Assemble self-contained PRIM_world .glb
    g = Glb3(generator="prim-theater-workbench")

    t_fl_alb = g.texture(fl_alb, kind="jpg", quality=92)
    t_fl_nrm = g.texture(fl_nrm, kind="jpg", quality=93)
    t_fl_orm = g.texture(fl_orm, kind="jpg", quality=92)
    m_floor = g.material("Floor", base_tex=t_fl_alb, normal_tex=t_fl_nrm, normal_scale=1.0, orm_tex=t_fl_orm, rough=1.0, metal=0.0)
    X0f, X1f, Z0f, Z1f = -6.5, 7.5, -6.3, 6.9
    fpos = np.array([[X0f, 0, Z0f], [X0f, 0, Z1f], [X1f, 0, Z1f], [X1f, 0, Z0f]], np.float32)
    fuv = np.stack([(fpos[:, 0] - X0f) / period, (fpos[:, 2] - Z0f) / period], axis=1).astype(np.float32)
    fnrm = np.array([[0, 1, 0]] * 4, np.float32)
    fidx = np.array([[0, 1, 2], [0, 2, 3]], np.int32)

    t_rk_alb = g.texture(rock["alb_u8"], kind="jpg", quality=88)
    t_rk_nrm = g.texture(rock["nrm_u8"], kind="jpg", quality=94)
    t_rk_orm = g.texture(rock["orm_u8"], kind="jpg", quality=86)
    t_rk_ems = g.texture(emis_u8, kind="jpg", quality=88)
    t_micro = g.texture(rock["micro_u8"], kind="jpg", quality=92)
    t_lich_tile = g.texture(lichen_tile_u8, kind="png")
    t_lich_mask = g.texture(lichen_mask_u8, kind="jpg", quality=90)
    m_rock = g.material(
        "TheaterRock",
        base_tex=t_rk_alb, normal_tex=t_rk_nrm, normal_scale=1.0,
        orm_tex=t_rk_orm, rough=1.0, metal=0.0,
        emis_tex=t_rk_ems, emis_factor=(1.0, 1.0, 1.0),
    )

    t_fr_sdf = g.texture(fronds["sdf_u8"], kind="png")
    t_fr_nrm = g.texture(fronds["nrm_u8"], kind="jpg", quality=93)
    m_fronds = g.material("TheaterFronds", base_tex=t_fr_sdf, normal_tex=t_fr_nrm, rough=0.45, metal=0.0, double=True)

    t_bf_alb = g.texture(baffles["alb_u8"], kind="jpg", quality=90)
    t_bf_nrm = g.texture(baffles["nrm_u8"], kind="jpg", quality=93)
    t_bf_orm = g.texture(baffles["orm_u8"], kind="jpg", quality=88)
    m_baffles = g.material("TheaterBaffles", base_tex=t_bf_alb, normal_tex=t_bf_nrm, orm_tex=t_bf_orm, rough=1.0, metal=0.0)

    g.markup = {
        "TheaterRock": {
            "shader": "rock_fracture",
            "normal_space": "object",
            "macro_normal_scale": 1.0,
            "micro_normal_strength": 0.20,
            "micro_scale": 16.0,
            "micro_normal": t_micro,
            "micro_tile": 0.48,
            "micro_tile_strength": 0.62,
            "ao_strength": 0.90,
            "ao_light_affect": 0.72,
            "edge_sheen": 0.12,
            "baked_light_strength": 1.0,
            "use_dual_bounce": True,
            "warm_cove_color": [1.0, 0.78, 0.50],
            "warm_cove_strength": 0.45,
            "frond_bounce_color": [0.22, 0.84, 0.94],
            "frond_bounce_strength": 0.78,
            "lichen_tile": t_lich_tile,
            "lichen_mask": t_lich_mask,
            "lichen_strength": 1.0,
            "lichen_threshold": 0.44,
            "lichen_tile_m": 0.36,
            "lichen_rim_glow": 0.72,
            "lichen_color": [0.54, 0.60, 0.53],
            "lichen_rim_color": [0.20, 0.88, 0.80],
        },
        "TheaterFronds": {
            "shader": "frond_sdf",
            "base_color": [0.18, 0.44, 0.48],
            "tip_color": [0.48, 0.88, 0.95],
            "glow_color": [0.24, 0.86, 0.96],
            "glow_strength": 0.95,
            "cutoff": 0.50,
        },
        "TheaterBaffles": {
            "shader": "baffle_coral",
            "albedo_tint": [0.96, 0.93, 0.88],
            "cove_glow_color": [1.0, 0.78, 0.50],
            "cove_glow_strength": 0.55,
            "normal_depth": 1.15,
        },
    }

    mesh_nodes = [
        ("TheaterRock", g.mesh("TheaterRock", rock["pos"], rock["nrm"], rock["idx"], m_rock, uv=rock["uv"])),
        ("Floor", g.mesh("Floor", fpos, fnrm, fidx, m_floor, uv=fuv)),
        ("Ornament_fronds", g.mesh("TheaterFronds", fronds["pos"], fronds["nrm"], fronds["idx"], m_fronds, uv=fronds["uv"])),
        ("Ornament_baffles", g.mesh("TheaterBaffles", baffles["pos"], baffles["nrm"], baffles["idx"], m_baffles, uv=baffles["uv"])),
    ]
    g.build(
        mesh_nodes,
        screen_light={"energy": float(params["screen_energy"]), "range": 14.0},
        ssr=True,
        ambient=(0.22, 0.23, 0.26),
        ambient_energy=0.14,
    )

    glb_path = out_dir / "theater_workbench.glb"
    tmp_path = out_dir / "theater_workbench.tmp.glb"
    total_bytes = g.write(tmp_path, "TheaterWorkbench")
    tmp_path.replace(glb_path)

    elapsed = round(time.time() - t0, 2)
    stats = {
        "glb_path": str(glb_path.resolve()),
        "glb_mb": round(total_bytes / (1024 * 1024), 2),
        "elapsed_s": elapsed,
        "rock_s": round(t_rock, 2),
        "rock_tris": int(len(rock["idx"])),
        "fronds_tris": int(len(fronds["idx"])),
        "baffles_tris": int(len(baffles["idx"])),
        "total_tris": int(len(rock["idx"]) + len(fronds["idx"]) + len(baffles["idx"]) + 2),
        "blocks": int(rock["n_blocks"][0]),
        "hero_frond_pos": [round(float(x), 3) for x in fronds["hero_pos"]],
        "hero_frond_nrm": [round(float(x), 3) for x in fronds["hero_nrm"]],
        "hero_baffle_pos": [round(float(x), 3) for x in baffles["hero_pos"]],
        "params": params,
    }
    (out_dir / "theater_workbench.json").write_text(json.dumps(stats, indent=2))
    print(f"Wrote {glb_path} ({stats['glb_mb']} MB, total={stats['total_tris']} tris) in {elapsed}s (rock={stats['rock_s']}s)")
    return stats


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(HERE / "workbench_out"))
    ap.add_argument("--params-json", default="")
    ap.add_argument("--quality", choices=["fast", "high"], default=None)
    ap.add_argument("--workers", type=int, default=min(6, os.cpu_count() or 4))
    a = ap.parse_args()
    ov = json.loads(a.params_json) if a.params_json else {}
    if a.quality:
        ov["quality"] = a.quality
    params = merge_params(ov)
    build_workbench_glb(params, Path(a.out), n_workers=a.workers)


if __name__ == "__main__":
    main()
