#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Full 12 m Continuous Fractured-Cave Theater + Biodigital Ornament Auditions + Baked Accent Light (Round 3).

Key upgrades from Round 2:
  1. True "found a theater-shaped fractured cave and set a level granite floor + screen into it":
     - Eliminates the smooth concrete baseboard cove skirt (blocks extend all the way down to y = -0.35 m
       to meet the flat polished granite floor cleanly) and eliminates the smooth front concrete tunnel
       (shallower natural rock fracture relief wraps cleanly around the screen wall too!).
     - Zero navy-blue void holes: 3-tier interlocking Rhombohedral Paris 2020 blocks over a guaranteed solid
       rock core (f_host + 0.08 m) so crevices always terminate on solid dark bedrock.
     - Cleaner ridges: slightly fuller smooth_r (1.6..3.0 cm) + 3-pass Taubin smooth + 125k tris kills
       pinched Marching Cubes / QEM sawtooth lips; smoother non-striped block warp kills horizontal zebra bands.
  2. Two toggleable biodigital ornament auditions packed in the same .glb (toggle live with keys 0/1/2):
     - `Ornament_girih_filigree`: Structural 5-fold girih vault ribs + single-layer Alpha-to-Coverage SDF filigree webs.
     - `Ornament_muqarnas_ca`: 100% opaque recursive Islamic Muqarnas / Cellular-Automata acoustic stalactite baffles.
  3. Static Baked Ornament Accent Bounce Light on the Rock (`emissiveTexture`):
     - Evaluates cosine-weighted, distance-attenuated, SDF-shadowed indirect light from the glowing ornament
       emitters directly onto every rock UV1 texel so dark rock crevices receive rich soft accent lighting
       at zero runtime dynamic-light cost!
"""
import argparse, json, os, sys, time
from multiprocessing import Pool
from pathlib import Path
import numpy as np
from scipy import ndimage
from skimage.measure import marching_cubes
import fast_simplification as fs
import xatlas

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import paris_blocks as pb
import rock_bake as rb
import ornaments_r3 as orn
from glb3_out import Glb3
from build_swatches import make_granite_floor
from build_theater_r2 import make_theater_chamber, taubin_smooth


def make_clean_block_warp_maps(seed: int = 2026, res: int = 256) -> tuple[np.ndarray, np.ndarray]:
    """Isotropic/oblique self-affine fracture relief WITHOUT horizontal periodic stripes (kills Panel D zebra banding)."""
    rng = np.random.default_rng(seed)
    m1 = pb._spectral_fbm(res, 1.35, 1.15, hurst=0.88, k_min=1.0, k_max=10.0, rng=rng)
    m2 = 1.0 - np.abs(pb._spectral_fbm(res, 1.4, 1.4, hurst=0.82, k_min=2.0, k_max=12.0, rng=rng) * 0.65)
    bed = 0.65 * m1 + 0.35 * m2
    lo, hi = np.percentile(bed, 1.5), np.percentile(bed, 98.5)
    bed_map = np.clip((bed - lo) / max(hi - lo, 1e-6), 0.0, 1.0).astype(np.float32)

    s1 = pb._spectral_fbm(res, 1.15, 1.55, hurst=0.86, k_min=1.0, k_max=11.0, rng=rng)
    s2 = 1.0 - np.abs(pb._spectral_fbm(res, 1.25, 1.45, hurst=0.80, k_min=2.0, k_max=13.0, rng=rng) * 0.65)
    steep = 0.62 * s1 + 0.38 * s2
    lo, hi = np.percentile(steep, 1.5), np.percentile(steep, 98.5)
    steep_map = np.clip((steep - lo) / max(hi - lo, 1e-6), 0.0, 1.0).astype(np.float32)
    return bed_map, steep_map


class FullCaveRockField:
    """100% continuous fractured-cave Rhombohedral SDF:
    - Extends all the way down to y=0 (meeting the level granite floor cleanly with ZERO smooth concrete cove!)
    - Extends all the way around the front screen wall with shallower geologic relief (0.28..1.0 depth ramp)
      while keeping the screen rectangle itself cleanly mounted and unobstructed.
    """

    def wall_ceil_sdf(self, x: np.ndarray, y: np.ndarray, z: np.ndarray) -> np.ndarray:
        """Pure wall + ceiling chamber SDF WITHOUT the floor plane (negative inside room, positive inside rock).
        Using this instead of ch.base_w keeps the entire level polished granite floor 100% clear of rock blocks
        while letting side/back/front fractured cave walls plunge cleanly all the way down to y = 0!
        """
        ch = self.ch
        C = ch.C
        t = ch.tz(z)
        w = ch.half_width(z)
        slope = C["wfan"] * C["fan_pow"] * t ** (C["fan_pow"] - 1) / 12.0
        cx = ch.center_x(z)
        dx = (np.abs(x - cx) - w) / np.sqrt(1.0 + slope ** 2 + (2.0 * C["curve"] * t / 12.0) ** 2)
        Hz = C["H0"] + (C["Hback"] - C["H0"]) * t ** 1.4
        xr = np.clip((x - cx) / w, -1.0, 1.0)
        ceil = Hz - C["vault"] * t * xr ** 2
        dc = (y - ceil) / 1.12
        dzf = -6.0 - z
        dzb = z - 6.0
        d = chm.smax(dx, dc, 0.7)
        d = chm.smax(d, dzb, 0.9)
        d = np.maximum(d, dzf)
        # Apply chamber meso-warp everywhere on walls/ceiling (fade only near screen rectangle)
        dx_s = np.maximum(np.abs(x) - 2.6, 0.0)
        dy_s = np.maximum(np.maximum(0.3 - y, y - 3.3), 0.0)
        dz_s = np.maximum(z + 6.0, 0.0)
        dist_s = np.sqrt(dx_s * dx_s + dy_s * dy_s + dz_s * dz_s)
        w_mask = chm.smoothstep(0.6, 2.6, dist_s)
        return (d + ch.warp(x, y, z) * w_mask).astype(np.float32)

    def __init__(self, seed: int = 2026):
        self.seed = seed
        self.ch = make_theater_chamber()
        self.bed_map, self.steep_map = make_clean_block_warp_maps(seed=seed + 31, res=256)

        # Three staggered Rhombohedral tiles -> 100% continuous interlocking fractured rock with zero gaps
        tile_s = 3.7
        raw_fg = pb.generate_block_tile("rhombohedral", seed=seed, tile_size=tile_s)
        raw_mg = pb.generate_block_tile("rhombohedral", seed=seed + 777, tile_size=tile_s * 1.08)
        raw_bg = pb.generate_block_tile("rhombohedral", seed=seed + 1337, tile_size=tile_s * 1.18)

        rng = np.random.default_rng(seed + 404)
        placed: list[pb.ImplicitBlock] = []
        tiers = [
            (raw_fg, tile_s, np.array([0.0, 2.0, 0.2], np.float32), -0.46, 0.14, 0.015, 0.028),
            (raw_mg, tile_s * 1.08, np.array([1.13, 1.47, 1.37], np.float32), -0.68, -0.02, 0.016, 0.030),
            (raw_bg, tile_s * 1.18, np.array([-0.89, 2.83, -1.11], np.float32), -0.88, -0.14, 0.018, 0.032),
        ]
        for raw_blocks, ts, ctr, hf_lo, hf_hi, sr_lo, sr_hi in tiers:
            for ix in range(-2, 3):
                for iy in range(-1, 3):
                    for iz in range(-2, 3):
                        offset = ctr + np.array([ix * ts, iy * ts, iz * ts], dtype=np.float32)
                        for blk in raw_blocks:
                            c_w = blk.center + offset
                            if (c_w[0] < -7.0 or c_w[0] > 8.0 or c_w[1] < -0.55 or c_w[1] > 6.6 or
                                    c_w[2] < -6.55 or c_w[2] > 7.2):
                                continue
                            # Keep the immediate screen rectangle (|x|<2.45, y in [0.40,3.25], z<-5.35) clear of deep protruding chunks
                            if abs(c_w[0]) < 2.45 and 0.40 < c_w[1] < 3.25 and c_w[2] < -5.35:
                                continue
                            # Use wall_ceil_sdf (no floor!) so ZERO blocks are placed in the open granite floor!
                            fh = float(-self.wall_ceil_sdf(
                                np.array([c_w[0]], np.float32),
                                np.array([c_w[1]], np.float32),
                                np.array([c_w[2]], np.float32),
                            )[0])
                            if fh < hf_lo or fh > hf_hi:
                                continue
                            off_w = blk.offsets + (blk.normals @ offset)
                            sr_w = float(np.clip(blk.smooth_r * 0.58, sr_lo, sr_hi))
                            pad = sr_w + 0.20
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
        self.b_lo = np.array([b.bbox_lo for b in placed], dtype=np.float32)
        self.b_hi = np.array([b.bbox_hi for b in placed], dtype=np.float32)
        self.b_tone = rng.uniform(0.84, 1.18, size=len(placed)).astype(np.float32)
        print(f"FullCaveRockField: placed {len(placed)} interlocking Rhombohedral blocks (walls+vault, open granite floor clear)")

    def cave_relief_mask(self, P: np.ndarray) -> np.ndarray:
        """Geologic relief factor in [0.22, 1.0]:
        - Never zero on walls/floor junction (no sprayed concrete cove!)
        - Gently calmer (~0.25) right on the screen plane (|x|<2.5, z<-5.1) so screen mounts cleanly on natural rock
        - Full 1.0 everywhere along side walls, floor contact, back wall, and ceiling vault!
        """
        x, y, z = P[:, 0], P[:, 1], P[:, 2]
        dx = np.maximum(np.abs(x) - 2.35, 0.0)
        dy = np.maximum(np.maximum(0.45 - y, y - 3.15), 0.0)
        dz = np.maximum(z + 5.95, 0.0)
        d_screen = np.sqrt(dx * dx + dy * dy + dz * dz)
        t_scr = np.clip((d_screen - 0.35) / 2.2, 0.0, 1.0)
        t_scr = t_scr * t_scr * (3.0 - 2.0 * t_scr)
        return (0.22 + 0.78 * t_scr).astype(np.float32)

    def backing_sdf(self, P: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        x, y, z = P[:, 0], P[:, 1], P[:, 2]
        f_host = (-self.wall_ceil_sdf(x, y, z)).astype(np.float32)
        rm = self.cave_relief_mask(P)
        # Solid guaranteed fractured bedrock core only 9 cm behind host -> ZERO sky/navy void holes!
        q1 = 0.707 * (x + y) * 1.45
        q2 = 0.707 * (y + z) * 1.35
        q3 = 0.707 * (x - z) * 1.25
        rough_back = 0.042 * (np.abs(np.sin(q1)) + np.abs(np.sin(q2)) - 0.85) + 0.028 * np.sin(q3 * 1.9 + q1)
        f_back = f_host + (0.09 + rough_back) * rm
        return f_host, rm, f_back.astype(np.float32)

    def eval_slab(self, P: np.ndarray) -> np.ndarray:
        f_host, rm, best = self.backing_sdf(P)
        band = np.abs(f_host) < 0.82
        if not np.any(band):
            return np.minimum(best, P[:, 1].astype(np.float32))
        b_idx = np.nonzero(band)[0]
        Pb = P[b_idx]
        rmb = rm[b_idx]
        p_lo, p_hi = Pb.min(axis=0), Pb.max(axis=0)

        warp_macro = 0.072
        base_inf = 0.032
        tex_scale_macro = 0.58
        max_reach = base_inf + warp_macro + 0.06

        for bi, blk in enumerate(self.blocks):
            lo, hi = self.b_lo[bi], self.b_hi[bi]
            if hi[0] < p_lo[0] or lo[0] > p_hi[0] or hi[1] < p_lo[1] or lo[1] > p_hi[1] or hi[2] < p_lo[2] or lo[2] > p_hi[2]:
                continue
            mask = (
                (Pb[:, 0] >= lo[0]) & (Pb[:, 0] <= hi[0]) &
                (Pb[:, 1] >= lo[1]) & (Pb[:, 1] <= hi[1]) &
                (Pb[:, 2] >= lo[2]) & (Pb[:, 2] <= hi[2])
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
            gn_len = np.maximum(np.linalg.norm(gn, axis=1, keepdims=True), 1e-8)
            n_unit = gn / gn_len
            r_mac = pb.triplanar_relief(Pn, n_unit, blk.phase_shift, self.bed_map, self.steep_map, tex_scale_macro)
            s = (base_inf + warp_macro * r_mac) * rmb[loc2]
            dw = pb.block_val_only(blk, Pn - n_unit * s[:, None]).astype(np.float32)
            # Keep screen quad strictly unobstructed (z < -5.82 inside screen rect)
            dw_masked = dw + (1.0 - rmb[loc2]) * 0.28
            best[gidx2] = np.minimum(best[gidx2], dw_masked)

        # Clean flat floor plane at y = 0 (cave walls plunge cleanly into the level polished granite floor!)
        best = np.minimum(best, P[:, 1].astype(np.float32))
        return best


_FIELD: FullCaveRockField | None = None
_VOL = None
_VOL_LO = None
_VOL_SP = None
_EMIT_POS = None
_EMIT_COL = None


def _eval_z_slab_worker(args):
    xs, ys, zs_slice = args
    X, Y, Z = np.meshgrid(xs, ys, zs_slice, indexing="ij")
    P = np.column_stack([X.ravel(), Y.ravel(), Z.ravel()])
    return _FIELD.eval_slab(P).reshape(len(xs), len(ys), len(zs_slice))


def _bake_chunk_worker(args):
    P0, N_lo = args
    fld = _FIELD
    p_lo = P0.min(axis=0) - 0.08
    p_hi = P0.max(axis=0) + 0.08
    reach = 0.032 + 0.072 + 0.06

    active: list[tuple[int, np.ndarray]] = []
    for bi, blk in enumerate(fld.blocks):
        lo, hi = fld.b_lo[bi] - 0.06, fld.b_hi[bi] + 0.06
        if hi[0] < p_lo[0] or lo[0] > p_hi[0] or hi[1] < p_lo[1] or lo[1] > p_hi[1] or hi[2] < p_lo[2] or lo[2] > p_hi[2]:
            continue
        mask = (
            (P0[:, 0] >= lo[0]) & (P0[:, 0] <= hi[0]) &
            (P0[:, 1] >= lo[1]) & (P0[:, 1] <= hi[1]) &
            (P0[:, 2] >= lo[2]) & (P0[:, 2] <= hi[2])
        )
        if not np.any(mask):
            continue
        idx = np.nonzero(mask)[0]
        d0 = pb.block_val_only(blk, P0[idx])
        kept = idx[d0 < reach].astype(np.int32)
        if len(kept) > 0:
            active.append((bi, kept))

    def eval_local(P, return_bid=False):
        _, rm, best = fld.backing_sdf(P)
        bid = np.full(len(P), -1, dtype=np.int32) if return_bid else None
        warp_macro, base_inf, tex_scale_macro = 0.072, 0.032, 0.58
        for bi, idx in active:
            blk = fld.blocks[bi]
            Pn = P[idx]
            rmb = rm[idx]
            _, gn = pb.block_val_and_grad(blk, Pn)
            gn_len = np.maximum(np.linalg.norm(gn, axis=1, keepdims=True), 1e-8)
            n_unit = gn / gn_len
            r_mac = pb.triplanar_relief(Pn, n_unit, blk.phase_shift, fld.bed_map, fld.steep_map, tex_scale_macro)
            s = (base_inf + warp_macro * r_mac) * rmb
            dw = pb.block_val_only(blk, Pn - n_unit * s[:, None]).astype(np.float32) + (1.0 - rmb) * 0.28
            imp = dw < best[idx]
            if np.any(imp):
                upd = idx[imp]
                best[upd] = dw[imp]
                if return_bid:
                    bid[upd] = bi
        return (best, bid) if return_bid else best

    def grad_local(P, eps=0.010):
        k = float(eps / np.sqrt(3.0))
        e0 = np.array([ k, -k, -k], np.float32)
        e1 = np.array([-k, -k,  k], np.float32)
        e2 = np.array([-k,  k, -k], np.float32)
        e3 = np.array([ k,  k,  k], np.float32)
        f0 = eval_local(P + e0)
        f1 = eval_local(P + e1)
        f2 = eval_local(P + e2)
        f3 = eval_local(P + e3)
        return (f0[:, None] * e0 + f1[:, None] * e1 + f2[:, None] * e2 + f3[:, None] * e3) / (4.0 * k * k)

    # 1. Newton-project P0 onto F=0 (2 steps)
    P = P0.copy()
    for _ in range(2):
        fv = eval_local(P)
        gv = grad_local(P, eps=0.010)
        gn = np.maximum(np.linalg.norm(gv, axis=1), 1e-6)
        step = np.clip(fv / gn, -0.024, 0.024)
        P = P - (gv / gn[:, None]) * step[:, None]
        drift = P - P0
        dlen = np.linalg.norm(drift, axis=1, keepdims=True)
        far = dlen[:, 0] > 0.036
        if np.any(far):
            P[far] = P0[far] + drift[far] * (0.036 / dlen[far])

    # 2. Smooth crisp Object-Space Normal (12 mm stencil -> zero sub-texel noise or sawtooth lips!)
    gv = grad_local(P, eps=0.012)
    n_hi = gv / np.maximum(np.linalg.norm(gv, axis=1, keepdims=True), 1e-8)
    ndot = np.sum(n_hi * N_lo, axis=1, keepdims=True)
    bad = ndot[:, 0] < 0.12
    if np.any(bad):
        n_hi[bad] = n_hi[bad] + (0.18 - ndot[bad]) * N_lo[bad]
        n_hi[bad] /= np.maximum(np.linalg.norm(n_hi[bad], axis=1, keepdims=True), 1e-8)

    # 3. 5-tap Volumetric SDF AO via trilinear lookup on vol
    vol, v_lo, v_sp = _VOL, _VOL_LO, _VOL_SP
    ao_steps = (0.025, 0.065, 0.14, 0.28, 0.48)
    ao_weights = (0.28, 0.26, 0.21, 0.15, 0.10)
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
    ao = np.clip(1.0 - 0.88 * occ, 0.08, 1.0)

    # 4. 3D SDF Curvature + Block Tone
    eps_c = 0.022
    kc = float(eps_c / np.sqrt(3.0))
    ce = [np.array([kc, -kc, -kc], np.float32), np.array([-kc, -kc, kc], np.float32),
          np.array([-kc, kc, -kc], np.float32), np.array([kc, kc, kc], np.float32)]
    f_center, bid = eval_local(P, return_bid=True)
    f_sum = np.zeros(len(P), dtype=np.float32)
    for ej in ce:
        f_sum += eval_local(P + ej)
    lap = (f_sum - 4.0 * f_center) / (eps_c * eps_c)
    curv = np.clip(0.5 + 0.045 * lap, 0.0, 1.0)
    blk_tone = np.ones(len(P), dtype=np.float32)
    vb = bid >= 0
    if np.any(vb):
        blk_tone[vb] = fld.b_tone[bid[vb]]

    # 5. Albedo & dry matte-stone roughness
    edge_boost = np.clip((curv - 0.53) * 2.0, 0.0, 1.0)
    cleft_dust = np.clip((0.46 - curv) * 2.0, 0.0, 1.0)
    rough = np.clip(0.86 - 0.08 * edge_boost + 0.08 * cleft_dust - 0.04 * (blk_tone - 1.0), 0.72, 0.96)

    strata_coord = P[:, 1] * 1.65 + 0.12 * P[:, 2] + 0.06 * np.sin(1.2 * P[:, 2])
    strata = 0.91 + 0.09 * np.sin(strata_coord * 2.0 * np.pi) + 0.05 * np.cos(strata_coord * 4.3)
    base_lin = np.array([0.056, 0.053, 0.052], dtype=np.float32)
    warm_lin = np.array([0.075, 0.066, 0.058], dtype=np.float32)
    mix_t = np.clip((blk_tone - 0.84) / 0.34, 0.0, 1.0)[:, None]
    rock_lin = ((1.0 - mix_t) * base_lin[None, :] + mix_t * warm_lin[None, :]) * strata[:, None]
    calm_z = np.clip((P[:, 2] + 5.7) / 2.0, 0.0, 1.0)[:, None]
    rock_lin = rock_lin * (0.48 + 0.52 * calm_z)
    rock_lin *= (0.55 + 0.45 * ao[:, None]) * (1.0 + 0.16 * edge_boost[:, None])
    alb_srgb = np.clip(rock_lin, 0.0, 1.0) ** (1.0 / 2.2)

    # 6. Baked Static Ornament Emissive Accent Bounce onto Rock (cosine-weighted + SDF shadow ray!)
    emis_lin = np.zeros((len(P), 3), dtype=np.float32)
    if _EMIT_POS is not None and len(_EMIT_POS) > 0:
        # Process emitters in small batches to keep RAM tiny
        e_pos = _EMIT_POS  # (E, 3)
        e_col = _EMIT_COL  # (E, 3) (already multiplied by emitter power)
        for ei in range(len(e_pos)):
            diff = e_pos[ei][None, :] - P
            d2 = np.einsum("ij,ij->i", diff, diff)
            near_e = d2 < 20.25  # within 4.5 m
            if not np.any(near_e):
                continue
            ii = np.nonzero(near_e)[0]
            dist = np.sqrt(d2[ii])
            ldir = diff[ii] / np.maximum(dist[:, None], 1e-6)
            ndotl = np.clip(np.sum(n_hi[ii] * ldir, axis=1), 0.0, 1.0)
            lit = ndotl > 0.01
            if not np.any(lit):
                continue
            ii2 = ii[lit]
            dist2 = dist[lit]
            ldir2 = ldir[lit]
            ndotl2 = ndotl[lit]
            # 2-tap mid-ray SDF visibility shadow check against vol (soft penumbra!)
            vis = np.ones(len(ii2), dtype=np.float32)
            for frac in (0.35, 0.70):
                sp_pt = P[ii2] + ldir2 * (dist2 * frac)[:, None]
                q = (sp_pt - v_lo[None, :]) / v_sp[None, :]
                coords = np.vstack([
                    np.clip(q[:, 0], 0.0, vol.shape[0] - 1.001),
                    np.clip(q[:, 1], 0.0, vol.shape[1] - 1.001),
                    np.clip(q[:, 2], 0.0, vol.shape[2] - 1.001),
                ])
                fd = ndimage.map_coordinates(vol, coords, order=1, mode="nearest")
                vis *= np.clip((fd + 0.04) / 0.18, 0.0, 1.0)
            atten = (ndotl2 * vis) / (d2[ii2] + 0.42)
            emis_lin[ii2] += atten[:, None] * e_col[ei][None, :]

    # Multiply by rock albedo so bounce light respects dark stone reflectance + crevice AO!
    emis_lin = np.clip(emis_lin * rock_lin * 3.8 * (0.35 + 0.65 * ao[:, None]), 0.0, 1.0)
    emis_srgb = emis_lin ** (1.0 / 2.2)

    return (n_hi.astype(np.float32), ao.astype(np.float32), rough.astype(np.float32),
            curv.astype(np.float32), alb_srgb.astype(np.float32), emis_srgb.astype(np.float32))


def main():
    global _FIELD, _VOL, _VOL_LO, _VOL_SP, _EMIT_POS, _EMIT_COL
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent / "theater_r3"))
    ap.add_argument("--tris", type=int, default=125000, help="Full-cave rock triangle budget")
    ap.add_argument("--res", type=int, default=2048, help="UV1 baked atlas resolution")
    ap.add_argument("--h", type=float, default=0.032, help="Marching cubes pitch in meters")
    ap.add_argument("--seed", type=int, default=2026)
    ap.add_argument("--workers", type=int, default=int(os.environ.get("CC_JOB_CPU", "6")))
    a = ap.parse_args()

    t0 = time.time()
    out_dir = Path(a.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")

    _FIELD = FullCaveRockField(seed=a.seed)
    n_workers = max(1, a.workers)

    # 1. Sample full-cave SDF grid in parallel FIRST so ornaments can conform cleanly to the actual protruding rock!
    lo = np.array([-6.45, -0.08, -6.25], dtype=np.float32)
    hi = np.array([ 7.45,  6.25,  6.85], dtype=np.float32)
    nx = int(np.ceil((hi[0] - lo[0]) / a.h)) + 1
    ny = int(np.ceil((hi[1] - lo[1]) / a.h)) + 1
    nz = int(np.ceil((hi[2] - lo[2]) / a.h)) + 1
    xs = np.linspace(lo[0], hi[0], nx, dtype=np.float32)
    ys = np.linspace(lo[1], hi[1], ny, dtype=np.float32)
    zs = np.linspace(lo[2], hi[2], nz, dtype=np.float32)
    print(f"Sampling full-cave SDF grid {nx}x{ny}x{nz} (h={a.h*100:.1f} cm) with {n_workers} workers...")

    slab_sz = max(8, nz // (n_workers * 3))
    slabs = [(xs, ys, zs[z0:min(z0 + slab_sz, nz)]) for z0 in range(0, nz, slab_sz)]
    with Pool(n_workers) as pool:
        vol_parts = pool.map(_eval_z_slab_worker, slabs)
    vol = np.concatenate(vol_parts, axis=2)
    sp = (float(xs[1] - xs[0]), float(ys[1] - ys[0]), float(zs[1] - zs[0]))
    sp_arr = np.array(sp, dtype=np.float32)
    print(f"  SDF grid done ({time.time() - t0:.1f}s)")

    # Helper to sample the actual finalized rock SDF (positive in open room air, negative inside solid rock)
    def sample_rock_sdf(pts: np.ndarray) -> np.ndarray:
        q = (pts - lo[None, :]) / sp_arr[None, :]
        coords = np.vstack([
            np.clip(q[:, 0], 0.0, vol.shape[0] - 1.001),
            np.clip(q[:, 1], 0.0, vol.shape[1] - 1.001),
            np.clip(q[:, 2], 0.0, vol.shape[2] - 1.001),
        ])
        return ndimage.map_coordinates(vol, coords, order=1, mode="nearest").astype(np.float32)

    # Build both biodigital ornament auditions conformed to the ACTUAL protruding rock surface!
    print("Generating biodigital ornament auditions conformed to actual rock SDF...")
    orn_girih = orn.build_girih_filigree_ornament(_FIELD.ch, rock_sdf_fn=sample_rock_sdf, seed=a.seed)
    orn_muq = orn.build_muqarnas_ca_ornament(_FIELD.ch, rock_sdf_fn=sample_rock_sdf, seed=a.seed)
    print(f"  Girih ribs: {len(orn_girih['ribs']['idx'])} tris, SDF filigree: {len(orn_girih['filigree']['idx'])} tris, {len(orn_girih['emitters'])} emitters")
    print(f"  Muqarnas baffles: {len(orn_muq['baffles']['idx'])} tris, coves: {len(orn_muq['coves']['idx'])} tris, {len(orn_muq['emitters'])} emitters")

    # Bake static indirect accent bounce from Girih+Filigree emitters (subdued teal-cyan accent washing vault & crevices)
    _EMIT_POS = np.array([e[0] for e in orn_girih["emitters"]], dtype=np.float32)
    _EMIT_COL = np.array([e[1] * e[2] for e in orn_girih["emitters"]], dtype=np.float32)

    # 2. Marching Cubes -> remove flat y=0 floor cap -> 3-pass Taubin smooth -> QEM decimate
    V, F, _, _ = marching_cubes(vol, level=0.0, spacing=sp)
    V = V.astype(np.float32) + lo[None, :]
    F = F.astype(np.int32)
    tri = V[F]
    fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    cent = tri.mean(axis=1)
    to_center = np.array([0.0, 1.8, 0.0], np.float32)[None, :] - cent
    if float(np.mean(np.sum(fn * to_center, axis=1))) < 0.0:
        F = F[:, [0, 2, 1]]

    tri = V[F]
    fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    fn_u = fn / np.maximum(np.linalg.norm(fn, axis=1, keepdims=True), 1e-12)
    cent = tri.mean(axis=1)
    is_floor = (cent[:, 1] < 0.025) & (fn_u[:, 1] > 0.88)
    F = F[~is_floor]
    V[np.abs(V[:, 1]) < 0.018, 1] = 0.0
    V, F = rb.weld_and_clean(V, F)
    raw_tris = len(F)

    # 3-pass Taubin smooth eliminates Marching Cubes diagonal staircase teeth before QEM
    V = taubin_smooth(V, F, iters=3, lam=0.33, mu=-0.35)

    v_s, f_s = V.astype(np.float32), F.astype(np.uint32)
    for _ in range(8):
        if len(f_s) <= a.tris:
            break
        red = min(0.85, 1.0 - a.tris / len(f_s))
        v_s, f_s = fs.simplify(v_s, f_s, target_reduction=red, agg=7)
        v_s, f_s = v_s.astype(np.float32), f_s.astype(np.uint32)
    V_lo, F_lo = rb.weld_and_clean(v_s.astype(np.float32), f_s.astype(np.int32))
    print(f"  Rock mesh: {raw_tris} -> {len(F_lo)} tris ({time.time() - t0:.1f}s)")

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
    print(f"  xatlas UV1: {len(pos)} verts, {len(idx)} tris ({time.time() - t0:.1f}s)")

    # 3. Rasterize UV1 + parallel Object-Space SDF & Baked Ornament Bounce Bake
    tan_dummy = np.zeros((len(pos), 4), dtype=np.float32); tan_dummy[:, 0] = 1.0; tan_dummy[:, 3] = 1.0
    rast = rb.rasterize_uv_attributes(pos, nrm, tan_dummy, uv, idx, res=a.res)
    mask = rast["mask"]
    ys, xs_uv = np.nonzero(mask)
    P0 = rast["pos"][ys, xs_uv]
    N_lo = rast["nrm"][ys, xs_uv]
    print(f"  Baking {a.res}x{a.res} object-space normal/ORM/albedo/bounce ({len(P0)} texels, cov={mask.mean():.3f})...")

    _VOL, _VOL_LO, _VOL_SP = vol, lo.copy(), np.array(sp, dtype=np.float32)

    order = np.argsort(P0[:, 2])
    inv_order = np.empty_like(order)
    inv_order[order] = np.arange(len(order))
    P0_s, N_s = P0[order], N_lo[order]
    n_chunks = n_workers * 8
    chunks = []
    for ci in range(n_chunks):
        s0 = (ci * len(P0_s)) // n_chunks
        s1 = ((ci + 1) * len(P0_s)) // n_chunks
        if s1 > s0:
            chunks.append((P0_s[s0:s1], N_s[s0:s1]))

    with Pool(n_workers) as pool:
        res_chunks = pool.map(_bake_chunk_worker, chunks)

    n_hi = np.concatenate([r[0] for r in res_chunks], axis=0)[inv_order]
    ao = np.concatenate([r[1] for r in res_chunks], axis=0)[inv_order]
    rough = np.concatenate([r[2] for r in res_chunks], axis=0)[inv_order]
    curv = np.concatenate([r[3] for r in res_chunks], axis=0)[inv_order]
    alb = np.concatenate([r[4] for r in res_chunks], axis=0)[inv_order]
    emis = np.concatenate([r[5] for r in res_chunks], axis=0)[inv_order]

    nrm_img = np.full((a.res, a.res, 3), 0.5, dtype=np.float32)
    nrm_img[ys, xs_uv] = np.clip(n_hi * 0.5 + 0.5, 0.0, 1.0)
    nrm_u8 = np.clip(rb.dilate_uv_image(nrm_img, mask, radius_px=12) * 255.0 + 0.5, 0, 255).astype(np.uint8)

    orm_img = np.zeros((a.res, a.res, 3), dtype=np.float32); orm_img[:, :] = (1.0, 0.86, 0.5)
    orm_img[ys, xs_uv, 0] = ao
    orm_img[ys, xs_uv, 1] = rough
    orm_img[ys, xs_uv, 2] = curv
    orm_u8 = np.clip(rb.dilate_uv_image(orm_img, mask, radius_px=12) * 255.0 + 0.5, 0, 255).astype(np.uint8)

    alb_img = np.full((a.res, a.res, 3), 0.16, dtype=np.float32)
    alb_img[ys, xs_uv] = alb
    alb_u8 = np.clip(rb.dilate_uv_image(alb_img, mask, radius_px=12) * 255.0 + 0.5, 0, 255).astype(np.uint8)

    emis_img = np.zeros((a.res, a.res, 3), dtype=np.float32)
    emis_img[ys, xs_uv] = emis
    emis_u8 = np.clip(rb.dilate_uv_image(emis_img, mask, radius_px=12) * 255.0 + 0.5, 0, 255).astype(np.uint8)

    # 4. Pack self-contained PRIM_world .glb with Rock + Granite Floor + BOTH toggleable Ornament Auditions!
    g = Glb3(generator="prim-grown-theater-r3-cave-ornaments")

    fl_mesh, fl_alb, fl_orm = make_granite_floor(seed=a.seed + 5, res=1024)
    fl_mesh["pos"] = np.array([[-6.5, 0.0, -6.30], [-6.5, 0.0, 6.90], [7.5, 0.0, 6.90], [7.5, 0.0, -6.30]], dtype=np.float32)
    t_fl_alb = g.texture(fl_alb, kind="jpg", quality=90)
    t_fl_orm = g.texture(fl_orm, kind="jpg", quality=90)
    m_floor = g.material("Floor", base_tex=t_fl_alb, orm_tex=t_fl_orm, rough=1.0, metal=0.0)
    g.mats[m_floor]["extensions"] = {"KHR_materials_clearcoat": {"clearcoatFactor": 1.0, "clearcoatRoughnessFactor": 0.03}}

    t_rk_alb = g.texture(alb_u8, kind="jpg", quality=90)
    t_rk_nrm = g.texture(nrm_u8, kind="png")
    t_rk_orm = g.texture(orm_u8, kind="jpg", quality=90)
    t_rk_ems = g.texture(emis_u8, kind="jpg", quality=88)
    m_rock = g.material("TheaterRock", base_tex=t_rk_alb, normal_tex=t_rk_nrm, normal_scale=1.0,
                        orm_tex=t_rk_orm, rough=1.0, metal=0.0, emis_tex=t_rk_ems, emis_factor=(1.0, 1.0, 1.0))

    # Audition 1 materials: structural girih ribs + SDF filigree webs
    m_ribs = g.material("GirihRibs", base_factor=(1.0, 1.0, 1.0), rough=0.52, metal=0.18)
    t_fil_sdf = g.texture(orn_girih["filigree"]["sdf_tex"], kind="png")
    m_filigree = g.material("GirihFiligreeSDF", base_tex=t_fil_sdf, rough=0.5, metal=0.2, double=True)

    # Audition 2 materials: Muqarnas CA baffles + recessed cove glow
    m_muq = g.material("MuqarnasBaffles", base_factor=(1.0, 1.0, 1.0), rough=0.62, metal=0.12)
    m_muq_cove = g.material("MuqarnasCoves", base_factor=(0.15, 0.12, 0.08), rough=0.4, metal=0.0,
                            emis_factor=(0.75, 0.52, 0.24), double=True)

    g.markup = {
        "Floor": {"clearcoat": 1.0, "clearcoat_roughness": 0.03},
        "TheaterRock": {
            "shader": "rock_fracture",
            "normal_space": "object",
            "macro_normal_scale": 1.0,
            "micro_normal_strength": 0.48,
            "micro_scale": 14.0,
            "ao_strength": 0.92,
            "ao_light_affect": 0.84,
            "edge_sheen": 0.10,
            "baked_light_strength": 1.0,
        },
        "GirihFiligreeSDF": {
            "shader": "filigree_sdf",
            "glow_color": [0.16, 0.72, 0.78],
            "glow_strength": 0.42,
            "cutoff": 0.50,
        },
    }

    # Build ornament meshes & group them under parent nodes `Ornament_girih_filigree` and `Ornament_muqarnas_ca`
    r_d = orn_girih["ribs"]
    f_d = orn_girih["filigree"]
    m_rib_mesh = g.mesh("GirihRibsMesh", r_d["pos"], r_d["nrm"], r_d["idx"], m_ribs, col=r_d["col"])
    m_fil_mesh = g.mesh("GirihFiligreeMesh", f_d["pos"], f_d["nrm"], f_d["idx"], m_filigree, uv=f_d["uv"])

    mb_d = orn_muq["baffles"]
    mc_d = orn_muq["coves"]
    m_muq_mesh = g.mesh("MuqarnasBafflesMesh", mb_d["pos"], mb_d["nrm"], mb_d["idx"], m_muq, col=mb_d["col"])
    m_mcove_mesh = g.mesh("MuqarnasCovesMesh", mc_d["pos"], mc_d["nrm"], mc_d["idx"], m_muq_cove)

    mesh_nodes = [
        ("TheaterRock", g.mesh("TheaterRock", pos, nrm, idx, m_rock, uv=uv)),
        ("Floor", g.mesh("Floor", fl_mesh["pos"], fl_mesh["nrm"], fl_mesh["idx"], m_floor, uv=fl_mesh["uv"])),
    ]
    g.build(mesh_nodes, screen_light={"energy": 1.0, "range": 14.0}, ssr=True, ambient=(0.24, 0.24, 0.27), ambient_energy=0.16)

    # Attach grouped ornament parent nodes to scene root so viewer toggles `Ornament_girih_filigree` / `Ornament_muqarnas_ca` cleanly
    n_ribs = g.node("GirihRibs", mesh=m_rib_mesh)
    n_fil = g.node("GirihFiligree", mesh=m_fil_mesh)
    g.root.append(g.node("Ornament_girih_filigree", children=[n_ribs, n_fil]))

    n_muq_b = g.node("MuqarnasBaffles", mesh=m_muq_mesh)
    n_muq_c = g.node("MuqarnasCoves", mesh=m_mcove_mesh)
    g.root.append(g.node("Ornament_muqarnas_ca", children=[n_muq_b, n_muq_c]))

    glb_path = out_dir / "theater_r3_cave.glb"
    total_bytes = g.write(glb_path, "GrownTheaterR3Cave")

    stats = {
        "glb_path": str(glb_path),
        "glb_bytes": total_bytes,
        "glb_mb": round(total_bytes / (1024 * 1024), 2),
        "blocks": len(_FIELD.blocks),
        "raw_tris": raw_tris,
        "rock_tris": int(len(idx)),
        "girih_ribs_tris": int(len(r_d["idx"])),
        "girih_filigree_tris": int(len(f_d["idx"])),
        "muqarnas_tris": int(len(mb_d["idx"]) + len(mc_d["idx"])),
        "uv_coverage": round(float(mask.mean()), 3),
        "ao_mean": round(float(ao.mean()), 3),
        "bounce_max": round(float(emis.max()), 3),
        "bounce_mean": round(float(emis.mean()), 4),
        "seconds": round(time.time() - t0, 1),
    }
    (out_dir / "theater_r3_stats.json").write_text(json.dumps(stats, indent=2))
    print(f"Wrote {glb_path} ({stats['glb_mb']} MB, rock={stats['rock_tris']} tris, girih={stats['girih_ribs_tris']+stats['girih_filigree_tris']} tris, muqarnas={stats['muqarnas_tris']} tris) in {stats['seconds']}s")


if __name__ == "__main__":
    main()
