#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Full 12 m Grown Theater rock shell (Round 2):
- Reuses chamber.py's accepted macroscale amphitheater geometry (8 x 12 x 3.6..5.4 m curved vault,
  calm screen wall with 1.2 m keep-out, flat y=0 dark polished granite clearcoat floor).
- Amplifies the walls, back, and vault with dense double-tier Rhombohedral Paris 2020 implicit blocks
  over a displaced fractured bedrock backing (zero smooth backing-wall gaps).
- Bakes a 2048x2048 OBJECT-SPACE analytical SDF normal map + Volumetric SDF AO + 3D Curvature map
  (zero xatlas UV-seam zipper ridges, zero TANGENT vertex bytes, dry matte stone micro-cleavage in
  client/world/rock_shader.gd).
- Old Iteration-5 rib tubes and surface glow wires are stripped so rock + film light can be judged cleanly.
"""
import argparse, json, os, sys, time
from multiprocessing import Pool
from pathlib import Path
import numpy as np
from scipy import ndimage
from skimage.measure import marching_cubes
import fast_simplification as fs
import xatlas
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import paris_blocks as pb
import rock_bake as rb
from glb3_out import Glb3, X0, X1, Z0, Z1, H
from build_swatches import make_granite_floor


def make_theater_chamber():
    """Accepted macroscale theater cavity (CHAMBERS['mixed'] with flat floor y=0)."""
    C = dict(chm.CHAMBERS["mixed"])
    C["ramp_rise"] = 0.0
    C["floor"] = "ramp"
    return chm.Chamber(C, h=0.06)


class FullTheaterRockField:
    """Amplifies the full amphitheater cavity SDF with double-tier Rhombohedral Paris 2020 blocks."""

    def __init__(self, seed: int = 2026):
        self.seed = seed
        self.ch = make_theater_chamber()
        self.bed_map, self.steep_map = pb.make_meso_warp_maps(seed=seed + 17, res=256)

        # Two staggered Rhombohedral tiles (foreground + recessed backing tier) scaled for the 8x12x5.4 m vault
        tile_s = 3.8
        raw_fg = pb.generate_block_tile("rhombohedral", seed=seed, tile_size=tile_s)
        raw_bg = pb.generate_block_tile("rhombohedral", seed=seed + 777, tile_size=tile_s * 1.12)

        rng = np.random.default_rng(seed + 404)
        placed: list[pb.ImplicitBlock] = []
        # Cover full chamber bounding box X in [-6.5, 7.5], Y in [-0.2, 6.4], Z in [-5.8, 6.8]
        tiers = [
            (raw_fg, tile_s, np.array([0.0, 2.2, 0.2], np.float32), -0.52, 0.16, 0.008, 0.022),
            (raw_bg, tile_s * 1.12, np.array([1.13, 2.91, 1.37], np.float32), -0.82, -0.08, 0.010, 0.026),
        ]
        for raw_blocks, ts, ctr, hf_lo, hf_hi, sr_lo, sr_hi in tiers:
            for ix in range(-2, 3):
                for iy in range(-1, 2):
                    for iz in range(-2, 3):
                        offset = ctr + np.array([ix * ts, iy * ts, iz * ts], dtype=np.float32)
                        for blk in raw_blocks:
                            c_w = blk.center + offset
                            if (c_w[0] < -6.8 or c_w[0] > 7.8 or c_w[1] < -0.2 or c_w[1] > 6.6 or
                                    c_w[2] < -5.4 or c_w[2] > 6.9):
                                continue
                            amp = float(self.ch.amp_mask(c_w[0], c_w[1], c_w[2]))
                            if amp < 0.08:
                                continue
                            # f_host < 0 inside solid rock, > 0 inside open room air
                            fh = float(-self.ch.base_w(c_w[0], c_w[1], c_w[2]))
                            if fh < hf_lo or fh > hf_hi:
                                continue
                            off_w = blk.offsets + (blk.normals @ offset)
                            sr_w = float(np.clip(blk.smooth_r * 0.48, sr_lo, sr_hi))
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
        print(f"FullTheaterRockField: placed {len(placed)} Rhombohedral blocks around amphitheater vault")

    def backing_sdf(self, P: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        """Returns (f_host, amp_mask, f_back) where f_back is rough displaced bedrock only ~14 cm behind f_host
        so deep inter-block crevices never expose a smooth plaster wall!
        """
        x, y, z = P[:, 0], P[:, 1], P[:, 2]
        f_host = (-self.ch.base_w(x, y, z)).astype(np.float32)
        amp = self.ch.amp_mask(x, y, z).astype(np.float32)
        # Displaced rhombohedral backing bedrock (steep oblique planes) inside crevices
        q1 = 0.707 * (x + y) * 1.35
        q2 = 0.707 * (y + z) * 1.25
        q3 = 0.707 * (x - z) * 1.15
        rough_back = 0.055 * (np.abs(np.sin(q1)) + np.abs(np.sin(q2)) - 0.85) + 0.032 * np.sin(q3 * 2.1 + q1)
        f_back = f_host + (0.14 + rough_back) * amp
        return f_host, amp, f_back.astype(np.float32)

    def eval_slab(self, P: np.ndarray) -> np.ndarray:
        """Evaluate full-theater amplified SDF at P: (N, 3) float32 (only tests blocks inside narrow surface shell)."""
        f_host, amp, best = self.backing_sdf(P)
        band = (np.abs(f_host) < 0.78) & (amp > 0.02)
        if not np.any(band):
            return best
        b_idx = np.nonzero(band)[0]
        Pb = P[b_idx]
        ab = amp[b_idx]
        p_lo = Pb.min(axis=0)
        p_hi = Pb.max(axis=0)

        warp_macro = 0.095
        base_inf = 0.022
        tex_scale_macro = 0.62
        max_reach = base_inf + warp_macro + 0.05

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
            s = (base_inf + warp_macro * r_mac) * ab[loc2]
            dw = pb.block_val_only(blk, Pn - n_unit * s[:, None]).astype(np.float32)
            # Smoothly blend block intrusion out near screen/floor calm zone
            dw_masked = dw + (1.0 - ab[loc2]) * 0.60
            best[gidx2] = np.minimum(best[gidx2], dw_masked)

        # Keep floor plane strictly flat at y = 0 (solid rock below y=0 -> f < 0 for y < 0)
        best = np.minimum(best, P[:, 1].astype(np.float32))
        return best


_FIELD: FullTheaterRockField | None = None
_VOL = None
_VOL_LO = None
_VOL_SP = None


def _eval_z_slab_worker(args):
    xs, ys, zs_slice = args
    X, Y, Z = np.meshgrid(xs, ys, zs_slice, indexing="ij")
    P = np.column_stack([X.ravel(), Y.ravel(), Z.ravel()])
    return _FIELD.eval_slab(P).reshape(len(xs), len(ys), len(zs_slice))


def taubin_smooth(V: np.ndarray, F: np.ndarray, iters: int = 2, lam: float = 0.32, mu: float = -0.34) -> np.ndarray:
    """Volume-preserving Taubin smoothing to remove Marching Cubes diagonal teeth without shrinking rock blocks."""
    n = len(V)
    # Build undirected edge list
    e0 = np.concatenate([F[:, 0], F[:, 1], F[:, 2], F[:, 1], F[:, 2], F[:, 0]])
    e1 = np.concatenate([F[:, 1], F[:, 2], F[:, 0], F[:, 0], F[:, 1], F[:, 2]])
    deg = np.bincount(e0, minlength=n).astype(np.float32)
    deg = np.maximum(deg, 1.0)[:, None]
    # Pin floor vertices y=0
    pinned = np.abs(V[:, 1]) < 0.015
    Vo = V.copy()
    for _ in range(iters):
        for w in (lam, mu):
            acc = np.zeros_like(Vo)
            np.add.at(acc, e0, Vo[e1])
            avg = acc / deg
            upd = Vo + w * (avg - Vo)
            upd[pinned] = Vo[pinned]
            Vo = upd
    return Vo


def _bake_chunk_worker(args):
    """Parallel high-to-low analytical SDF baker for a chunk of UV1 surface texels (Object-Space Normals!)."""
    P0, N_lo = args
    fld = _FIELD
    p_lo = P0.min(axis=0) - 0.08
    p_hi = P0.max(axis=0) + 0.08
    reach = 0.022 + 0.095 + 0.06

    # Pre-filter active blocks for this texel chunk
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
        _, amp, best = fld.backing_sdf(P)
        bid = np.full(len(P), -1, dtype=np.int32) if return_bid else None
        warp_macro, base_inf, tex_scale_macro = 0.095, 0.022, 0.62
        for bi, idx in active:
            blk = fld.blocks[bi]
            Pn = P[idx]
            ab = amp[idx]
            _, gn = pb.block_val_and_grad(blk, Pn)
            gn_len = np.maximum(np.linalg.norm(gn, axis=1, keepdims=True), 1e-8)
            n_unit = gn / gn_len
            r_mac = pb.triplanar_relief(Pn, n_unit, blk.phase_shift, fld.bed_map, fld.steep_map, tex_scale_macro)
            s = (base_inf + warp_macro * r_mac) * ab
            dw = pb.block_val_only(blk, Pn - n_unit * s[:, None]).astype(np.float32) + (1.0 - ab) * 0.60
            imp = dw < best[idx]
            if np.any(imp):
                upd = idx[imp]
                best[upd] = dw[imp]
                if return_bid:
                    bid[upd] = bi
        return (best, bid) if return_bid else best

    def grad_local(P, eps=0.008):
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

    # 1. Newton-project P0 onto exact F=0 (2 steps, clamped +-3.5 cm)
    P = P0.copy()
    for _ in range(2):
        fv = eval_local(P)
        gv = grad_local(P, eps=0.008)
        gn = np.maximum(np.linalg.norm(gv, axis=1), 1e-6)
        step = np.clip(fv / gn, -0.024, 0.024)
        P = P - (gv / gn[:, None]) * step[:, None]
        drift = P - P0
        dlen = np.linalg.norm(drift, axis=1, keepdims=True)
        far = dlen[:, 0] > 0.036
        if np.any(far):
            P[far] = P0[far] + drift[far] * (0.036 / dlen[far])

    # 2. High-detail Object-Space Normal at Nyquist-clean 10 mm stencil (smooth crisp bevels, zero sub-texel noise!)
    gv = grad_local(P, eps=0.010)
    n_hi = gv / np.maximum(np.linalg.norm(gv, axis=1, keepdims=True), 1e-8)
    ndot = np.sum(n_hi * N_lo, axis=1, keepdims=True)
    bad = ndot[:, 0] < 0.08
    if np.any(bad):
        n_hi[bad] = n_hi[bad] + (0.12 - ndot[bad]) * N_lo[bad]
        n_hi[bad] /= np.maximum(np.linalg.norm(n_hi[bad], axis=1, keepdims=True), 1e-8)

    # 3. 5-tap Volumetric SDF AO via trilinear lookup on the meso SDF volume
    vol, v_lo, v_sp = _VOL, _VOL_LO, _VOL_SP
    ao_steps = (0.025, 0.060, 0.13, 0.25, 0.44)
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
    ao = np.clip(1.0 - 0.90 * occ, 0.06, 1.0)

    # 4. 3D SDF Curvature + Block Tone
    eps_c = 0.018
    kc = float(eps_c / np.sqrt(3.0))
    ce = [np.array([kc, -kc, -kc], np.float32), np.array([-kc, -kc, kc], np.float32),
          np.array([-kc, kc, -kc], np.float32), np.array([kc, kc, kc], np.float32)]
    f_center, bid = eval_local(P, return_bid=True)
    f_sum = np.zeros(len(P), dtype=np.float32)
    for ej in ce:
        f_sum += eval_local(P + ej)
    lap = (f_sum - 4.0 * f_center) / (eps_c * eps_c)
    curv = np.clip(0.5 + 0.055 * lap, 0.0, 1.0)
    blk_tone = np.ones(len(P), dtype=np.float32)
    vb = bid >= 0
    if np.any(vb):
        blk_tone[vb] = fld.b_tone[bid[vb]]

    # 5. Albedo & dry matte-stone roughness
    edge_boost = np.clip((curv - 0.53) * 2.0, 0.0, 1.0)
    cleft_dust = np.clip((0.46 - curv) * 2.0, 0.0, 1.0)
    rough = np.clip(0.86 - 0.08 * edge_boost + 0.08 * cleft_dust - 0.04 * (blk_tone - 1.0), 0.72, 0.96)

    strata_coord = P[:, 1] * 1.85 + 0.14 * P[:, 2] + 0.08 * np.sin(1.4 * P[:, 2])
    strata = 0.89 + 0.12 * np.sin(strata_coord * 2.0 * np.pi) + 0.06 * np.cos(strata_coord * 4.7)
    base_lin = np.array([0.058, 0.054, 0.052], dtype=np.float32)
    warm_lin = np.array([0.076, 0.067, 0.059], dtype=np.float32)
    mix_t = np.clip((blk_tone - 0.84) / 0.34, 0.0, 1.0)[:, None]
    rock_lin = ((1.0 - mix_t) * base_lin[None, :] + mix_t * warm_lin[None, :]) * strata[:, None]
    # Keep screen wall subtly darker and calm
    calm_z = np.clip((P[:, 2] + 5.6) / 2.2, 0.0, 1.0)[:, None]
    rock_lin = rock_lin * (0.42 + 0.58 * calm_z)
    rock_lin *= (0.52 + 0.48 * ao[:, None]) * (1.0 + 0.20 * edge_boost[:, None])
    alb_srgb = np.clip(rock_lin, 0.0, 1.0) ** (1.0 / 2.2)

    return n_hi.astype(np.float32), ao.astype(np.float32), rough.astype(np.float32), curv.astype(np.float32), alb_srgb.astype(np.float32)


def main():
    global _FIELD, _VOL, _VOL_LO, _VOL_SP
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent / "theater_r2"))
    ap.add_argument("--tris", type=int, default=115000, help="Full-theater rock triangle budget")
    ap.add_argument("--res", type=int, default=2048, help="UV1 object-space baked atlas resolution")
    ap.add_argument("--h", type=float, default=0.032, help="Marching cubes pitch in meters")
    ap.add_argument("--seed", type=int, default=2026)
    ap.add_argument("--workers", type=int, default=int(os.environ.get("CC_JOB_CPU", "6")))
    a = ap.parse_args()

    t0 = time.time()
    out_dir = Path(a.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")

    _FIELD = FullTheaterRockField(seed=a.seed)
    n_workers = max(1, a.workers)

    # 1. Evaluate 3D SDF grid in parallel Z slabs
    lo = np.array([-6.0, -0.08, -6.12], dtype=np.float32)
    hi = np.array([ 7.0,  6.10,  6.25], dtype=np.float32)
    nx = int(np.ceil((hi[0] - lo[0]) / a.h)) + 1
    ny = int(np.ceil((hi[1] - lo[1]) / a.h)) + 1
    nz = int(np.ceil((hi[2] - lo[2]) / a.h)) + 1
    xs = np.linspace(lo[0], hi[0], nx, dtype=np.float32)
    ys = np.linspace(lo[1], hi[1], ny, dtype=np.float32)
    zs = np.linspace(lo[2], hi[2], nz, dtype=np.float32)
    print(f"Sampling full-theater SDF grid {nx}x{ny}x{nz} (h={a.h*100:.1f} cm) with {n_workers} workers...")

    slab_sz = max(8, nz // (n_workers * 3))
    slabs = [(xs, ys, zs[z0:min(z0 + slab_sz, nz)]) for z0 in range(0, nz, slab_sz)]
    with Pool(n_workers) as pool:
        vol_parts = pool.map(_eval_z_slab_worker, slabs)
    vol = np.concatenate(vol_parts, axis=2)
    sp = (float(xs[1] - xs[0]), float(ys[1] - ys[0]), float(zs[1] - zs[0]))
    print(f"  SDF grid done ({time.time() - t0:.1f}s)")

    # 2. Marching Cubes + orient inward into room + remove flat floor faces (replaced by clean granite quad)
    V, F, _, _ = marching_cubes(vol, level=0.0, spacing=sp)
    V = V.astype(np.float32) + lo[None, :]
    F = F.astype(np.int32)
    # Orient normals into the open theater cavity (toward (0, 1.8, 0))
    tri = V[F]
    fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    cent = tri.mean(axis=1)
    to_center = np.array([0.0, 1.8, 0.0], np.float32)[None, :] - cent
    if float(np.mean(np.sum(fn * to_center, axis=1))) < 0.0:
        F = F[:, [0, 2, 1]]

    # Remove floor cap triangles (y < 0.015 and facing +Y); clean granite floor mesh covers y=0
    tri = V[F]
    fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    fn_u = fn / np.maximum(np.linalg.norm(fn, axis=1, keepdims=True), 1e-12)
    cent = tri.mean(axis=1)
    is_floor = (cent[:, 1] < 0.025) & (fn_u[:, 1] > 0.88)
    F = F[~is_floor]
    V[np.abs(V[:, 1]) < 0.018, 1] = 0.0
    V, F = rb.weld_and_clean(V, F)
    raw_tris = len(F)

    # Light volume-preserving Taubin smoothing kills Marching Cubes diagonal teeth before QEM
    V = taubin_smooth(V, F, iters=2, lam=0.30, mu=-0.32)

    # Multi-pass QEM decimation to VR budget (~115k rock tris)
    v_s, f_s = V.astype(np.float32), F.astype(np.uint32)
    for _ in range(8):
        if len(f_s) <= a.tris:
            break
        red = min(0.85, 1.0 - a.tris / len(f_s))
        v_s, f_s = fs.simplify(v_s, f_s, target_reduction=red, agg=7)
        v_s, f_s = v_s.astype(np.float32), f_s.astype(np.uint32)
    V_lo, F_lo = rb.weld_and_clean(v_s.astype(np.float32), f_s.astype(np.int32))
    print(f"  Rock mesh: {raw_tris} -> {len(F_lo)} tris ({time.time() - t0:.1f}s)")

    # Smooth vertex normals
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
    print(f"  xatlas UV1: {len(pos)} verts, {len(idx)} tris ({time.time() - t0:.1f}s)")

    # 3. Rasterize UV1 attributes and run parallel Object-Space High-to-Low Bake
    tan_dummy = np.zeros((len(pos), 4), dtype=np.float32); tan_dummy[:, 0] = 1.0; tan_dummy[:, 3] = 1.0
    rast = rb.rasterize_uv_attributes(pos, nrm, tan_dummy, uv, idx, res=a.res)
    mask = rast["mask"]
    ys, xs_uv = np.nonzero(mask)
    P0 = rast["pos"][ys, xs_uv]
    N_lo = rast["nrm"][ys, xs_uv]
    print(f"  Baking {a.res}x{a.res} object-space normal/ORM/albedo ({len(P0)} texels, cov={mask.mean():.3f})...")

    _VOL = vol
    _VOL_LO = lo.copy()
    _VOL_SP = np.array(sp, dtype=np.float32)

    # Partition covered texels into spatial chunks (sorted by Z so each chunk touches minimal blocks!)
    order = np.argsort(P0[:, 2])
    inv_order = np.empty_like(order)
    inv_order[order] = np.arange(len(order))
    P0_s = P0[order]
    N_s = N_lo[order]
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

    # Pack images + 12-px chart border dilation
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

    # 4. Pack PRIM_world .glb (Rock + Accepted Dark Polished Granite Clearcoat Floor + Screen/Speakers/Spawn)
    g = Glb3(generator="prim-grown-theater-r2-rhombohedral")
    # Enlarge floor quad to cover full curved amphitheater plan (X in [-6, 7], Z in [-6.05, 6.15])
    fl_mesh, fl_alb, fl_orm = make_granite_floor(seed=a.seed + 5, res=1024)
    fl_mesh["pos"] = np.array([[-6.0, 0.0, -6.05], [-6.0, 0.0, 6.15], [7.0, 0.0, 6.15], [7.0, 0.0, -6.05]], dtype=np.float32)
    t_fl_alb = g.texture(fl_alb, kind="jpg", quality=90)
    t_fl_orm = g.texture(fl_orm, kind="jpg", quality=90)
    m_floor = g.material("Floor", base_tex=t_fl_alb, orm_tex=t_fl_orm, rough=1.0, metal=0.0)
    g.mats[m_floor]["extensions"] = {"KHR_materials_clearcoat": {"clearcoatFactor": 1.0, "clearcoatRoughnessFactor": 0.03}}

    t_rk_alb = g.texture(alb_u8, kind="jpg", quality=90)
    t_rk_nrm = g.texture(nrm_u8, kind="png")  # lossless object-space normal map
    t_rk_orm = g.texture(orm_u8, kind="jpg", quality=90)
    m_rock = g.material("TheaterRock", base_tex=t_rk_alb, normal_tex=t_rk_nrm, normal_scale=1.0, orm_tex=t_rk_orm, rough=1.0, metal=0.0)

    g.markup = {
        "Floor": {"clearcoat": 1.0, "clearcoat_roughness": 0.03},
        "TheaterRock": {
            "shader": "rock_fracture",
            "normal_space": "object",
            "macro_normal_scale": 1.0,
            "micro_normal_strength": 0.42,
            "micro_scale": 18.0,
            "ao_strength": 0.94,
            "ao_light_affect": 0.84,
            "edge_sheen": 0.12,
        },
    }

    mesh_nodes = [
        ("TheaterRock", g.mesh("TheaterRock", pos, nrm, idx, m_rock, uv=uv)),
        ("Floor", g.mesh("Floor", fl_mesh["pos"], fl_mesh["nrm"], fl_mesh["idx"], m_floor, uv=fl_mesh["uv"])),
    ]
    g.build(mesh_nodes, screen_light={"energy": 1.0, "range": 14.0}, ssr=True, ambient=(0.24, 0.24, 0.27), ambient_energy=0.18)
    glb_path = out_dir / "theater_r2_rhombohedral.glb"
    total_bytes = g.write(glb_path, "GrownTheaterR2Rhombohedral")

    stats = {
        "glb_path": str(glb_path),
        "glb_bytes": total_bytes,
        "glb_mb": round(total_bytes / (1024 * 1024), 2),
        "image_bytes": g.image_bytes,
        "blocks": len(_FIELD.blocks),
        "raw_tris": raw_tris,
        "rock_tris": int(len(idx)),
        "uv_verts": int(len(pos)),
        "uv_coverage": round(float(mask.mean()), 3),
        "ao_mean": round(float(ao.mean()), 3),
        "curv_std": round(float(curv.std()), 3),
        "seconds": round(time.time() - t0, 1),
    }
    (out_dir / "theater_r2_stats.json").write_text(json.dumps(stats, indent=2))
    print(f"Wrote {glb_path} ({stats['glb_mb']} MB, {stats['rock_tris']} tris) in {stats['seconds']}s")


if __name__ == "__main__":
    main()
