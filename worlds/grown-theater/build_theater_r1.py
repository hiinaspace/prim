#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Theater rock, round 1 (rock + floor, no ornament, nothing in the rock glows).

Macro: slanted tabular strata (8A/8B layout): Paris-2020 `tabular` block tiles (bedding planes plus cross-joints) rotated by a dip and
strike so the beds read as slanted slabs across every wall and the vault. Meso: the R-line chipped block edges (smooth-intersection
rounding + triplanar fracture relief), plus a fine chip relief that exists only in the bake. Micro: the high-to-low object-space
normal bake (higher resolution than R3) and a tiling sub-centimetre micro normal the shader blends in triplanar (rock_shader.gd).
The rock keeps an `emissiveTexture` slot for baked light from later ornament; it is left out here (black), so nothing glows.
Floor: dark diffuse granite tiles with grout lines and a bevel normal map, no clearcoat.

  uv run worlds/grown-theater/build_theater_r1.py --variant strata --out OUT            # full build (cluster: --workers $CC_JOB_CPU)
  uv run worlds/grown-theater/build_theater_r1.py --variant strata --preview --out OUT  # coarse unbaked mesh in about a minute, for macro judging

Variants (one clear difference, same floor and light):
  strata         every tier is tabular (dipping slabs), so the strata read is as pure as the 8A/8B layout.
  strata-blocks  the foreground tier is the R-line rhombohedral blocks (small, many-faced); the two deeper tiers are the same dipping strata,
                 so the block structure shows through the strata on the nearest surface.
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
import build_theater_r3 as r3
from glb3_out import Glb3
from build_theater_r2 import make_theater_chamber, taubin_smooth

# ---------------------------------------------------------------------------------------------------------------------------------
# strata field

DIP_DEG = 24.0      # beds dip across the room (rotation about the long axis)
PLUNGE_DEG = 7.0    # and a little along it
FINE_AMP = 0.011    # bake-only fine chip relief amplitude, metres
FINE_SCALE = 4.0    # its triplanar scale (cycles per metre of the 256 px relief tile)


def strata_rotation(dip=DIP_DEG, plunge=PLUNGE_DEG) -> np.ndarray:
    a, b = np.radians(dip), np.radians(plunge)
    rz = np.array([[np.cos(a), -np.sin(a), 0], [np.sin(a), np.cos(a), 0], [0, 0, 1]], np.float32)
    rx = np.array([[1, 0, 0], [0, np.cos(b), -np.sin(b)], [0, np.sin(b), np.cos(b)]], np.float32)
    return (rz @ rx).astype(np.float32)


VARIANTS = {
    # (archetype, tile size m, seed offset, lattice centre, host-depth band lo/hi, rounding radius lo/hi)
    "strata": [
        ("tabular", 4.6, 0, (0.0, 2.0, 0.2), -1.2, 0.6, 0.006, 0.012),
        ("tabular", 6.2, 777, (1.1, 1.5, 1.4), -1.7, 0.7, 0.006, 0.012),
        ("tabular", 8.0, 1337, (-0.9, 2.8, -1.1), -2.4, 0.8, 0.006, 0.012),
    ],
    "strata-blocks": [
        ("rhombohedral", 3.7, 0, (0.0, 2.0, 0.2), -0.9, 0.6, 0.006, 0.012),
        ("tabular", 6.2, 777, (1.1, 1.5, 1.4), -1.7, 0.7, 0.006, 0.012),
        ("tabular", 8.0, 1337, (-0.9, 2.8, -1.1), -2.4, 0.8, 0.006, 0.012),
    ],
}
# per tier (finest first): block-height scatter, tilt slope scatter, joint depth, joint half width (m)
T_PARAMS = {
    "strata": dict(hamp=(0.030, 0.070, 0.120), tilt=(0.030, 0.045, 0.060), gdep=(0.070, 0.140, 0.300), gw=(0.016, 0.020, 0.028)),
    "strata-blocks": dict(hamp=(0.012, 0.060, 0.100), tilt=(0.025, 0.025, 0.030), gdep=(0.035, 0.120, 0.300), gw=(0.012, 0.026, 0.036)),
}
G_MAX = 0.32
GRID_LO = np.array([-6.45, -0.08, -6.85], np.float32)
GRID_HI = np.array([7.45, 6.25, 6.85], np.float32)
SURF_IN = 0.10      # the un-jointed rock surface sits this far behind the host wall; block heights and joints move it around that


class StrataRockField(r3.FullCaveRockField):
    """The R3 cave (walls and vault down to the level floor) as ONE fractured rock mass: the host surface is displaced per block (height and a small tilt,
    so every block face is a facet of the wall) and cut by joints (narrow V grooves along each tier's block boundaries, mostly shallow, deep in places).
    Nothing floats: the surface is always the wall, so there is no backing matrix and no unsupported slab."""

    def __init__(self, variant: str = "strata", seed: int = 2026, warp_macro: float = 0.06, base_inf: float = 0.0, tile_scale: float = 1.0):
        self.seed = seed
        self.variant = variant
        self.ch = make_theater_chamber()
        self.bed_map, self.steep_map = r3.make_clean_block_warp_maps(seed=seed + 31, res=256)
        self.warp_macro = warp_macro
        self.base_inf = base_inf
        self.tex_scale_macro = 0.58
        self.R = strata_rotation()
        self.bed_normal = (self.R @ np.array([0.0, 1.0, 0.0], np.float32)).astype(np.float32)
        rng = np.random.default_rng(seed + 404)
        placed: list[pb.ImplicitBlock] = []
        tier_of: list[int] = []
        for k, (arch, ts, soff, ctr, hf_lo, hf_hi, sr_lo, sr_hi) in enumerate(VARIANTS[variant]):
            ts = ts * (tile_scale if arch == "tabular" else 1.0)
            raw = pb.generate_block_tile(arch, seed=seed + soff, tile_size=ts)
            ctr = np.array(ctr, np.float32)
            R = np.eye(3, dtype=np.float32) if arch == "rhombohedral" else self.R
            span = int(np.ceil(11.0 / ts))
            n_before = len(placed)
            centers = np.array([b.center for b in raw], np.float32)
            for ix in range(-span, span + 1):
                for iy in range(-span, span + 1):
                    for iz in range(-span, span + 1):
                        offset = ctr + np.array([ix * ts, iy * ts, iz * ts], np.float32)
                        c_w = (centers + offset) @ R.T
                        ok = ((c_w[:, 0] > -7.5) & (c_w[:, 0] < 8.5) & (c_w[:, 1] > -1.2) & (c_w[:, 1] < 7.4)
                              & (c_w[:, 2] > -7.2) & (c_w[:, 2] < 7.9))
                        if not np.any(ok):
                            continue
                        sel = np.nonzero(ok)[0]
                        fh = -self.wall_ceil_sdf(c_w[sel, 0].astype(np.float32), c_w[sel, 1].astype(np.float32), c_w[sel, 2].astype(np.float32))
                        for kk, j in enumerate(sel):
                            blk = raw[j]
                            if fh[kk] < hf_lo - 1.4 * blk.inscribed_r or fh[kk] > hf_hi + 1.4 * blk.inscribed_r:
                                continue
                            n_w = (blk.normals @ R.T).astype(np.float32)
                            off_w = (blk.offsets + blk.normals @ offset).astype(np.float32)
                            sr_w = float(np.clip(blk.smooth_r * 0.30, sr_lo, sr_hi))
                            pad = sr_w + 0.30
                            lo_l = blk.bbox_lo - blk.center + centers[j] + offset - pad
                            hi_l = blk.bbox_hi - blk.center + centers[j] + offset + pad
                            corners = np.array([[x, y, z] for x in (lo_l[0], hi_l[0]) for y in (lo_l[1], hi_l[1]) for z in (lo_l[2], hi_l[2])], np.float32) @ R.T
                            placed.append(pb.ImplicitBlock(
                                normals=n_w, offsets=off_w, smooth_r=sr_w,
                                bbox_lo=corners.min(axis=0), bbox_hi=corners.max(axis=0),
                                center=c_w[j].astype(np.float32), inscribed_r=blk.inscribed_r,
                                phase_shift=rng.uniform(0.0, 1.0, size=3).astype(np.float32)))
                            tier_of.append(k)
            print(f"  tier {arch} tile {ts} m: {len(placed) - n_before} blocks")
        self.blocks = placed
        n = len(placed)
        self.tier_of = np.array(tier_of, np.int32)
        self.b_lo = np.array([b.bbox_lo for b in placed], dtype=np.float32)
        self.b_hi = np.array([b.bbox_hi for b in placed], dtype=np.float32)
        self.b_tone = rng.uniform(0.84, 1.18, size=n).astype(np.float32)
        kt = self.tier_of
        tp = T_PARAMS[variant]
        self.t_gw = tp['gw']
        self.b_h = (rng.uniform(-1.0, 1.0, size=n) * np.array(tp['hamp'], np.float32)[kt]).astype(np.float32)
        tv = rng.normal(size=(n, 3)).astype(np.float32)
        self.b_tilt = (tv / np.linalg.norm(tv, axis=1, keepdims=True) * (rng.uniform(0.3, 1.0, size=n) * np.array(tp['tilt'], np.float32)[kt])[:, None]).astype(np.float32)
        deep = np.where(rng.uniform(size=n) < 0.14, 2.2, 1.0)
        self.b_gd = (np.array(tp['gdep'], np.float32)[kt] * (0.35 + 0.65 * rng.uniform(size=n)) * deep).astype(np.float32)
        self.b_center = np.array([b.center for b in placed], np.float32)
        print(f"StrataRockField[{variant}]: {n} blocks, bed normal {self.bed_normal}")

    def host(self, P: np.ndarray):
        x, y, z = P[:, 0], P[:, 1], P[:, 2]
        f_host = (-self.wall_ceil_sdf(x, y, z)).astype(np.float32)
        rm = self.cave_relief_mask(P)
        return f_host, rm

    def sdf(self, P: np.ndarray, fine: bool = False, want_bid: bool = False, active=None):
        """Signed distance (solid is negative) of the fractured shell. `active` limits the block loop to those global block indices (bake chunks)."""
        f_host, rm = self.host(P)
        base = f_host + SURF_IN * rm
        band = np.abs(f_host) < 1.0
        bid_out = np.full(len(P), -1, dtype=np.int32) if want_bid else None
        f = base.copy()
        if np.any(band):
            b_idx = np.nonzero(band)[0]
            Pb, rmb = P[b_idx], rm[b_idx]
            p_lo, p_hi = Pb.min(axis=0), Pb.max(axis=0)
            D = np.zeros(len(Pb), np.float32)
            G = np.zeros(len(Pb), np.float32)
            n_tiers = int(self.tier_of.max()) + 1
            tier_best = [np.full(len(Pb), 1e3, np.float32) for _ in range(n_tiers)]
            tier_bi = [np.full(len(Pb), -1, np.int32) for _ in range(n_tiers)]
            cand = range(len(self.blocks)) if active is None else active
            for bi in cand:
                lo, hi = self.b_lo[bi], self.b_hi[bi]
                if hi[0] < p_lo[0] or lo[0] > p_hi[0] or hi[1] < p_lo[1] or lo[1] > p_hi[1] or hi[2] < p_lo[2] or lo[2] > p_hi[2]:
                    continue
                m = ((Pb[:, 0] >= lo[0]) & (Pb[:, 0] <= hi[0]) & (Pb[:, 1] >= lo[1]) & (Pb[:, 1] <= hi[1]) & (Pb[:, 2] >= lo[2]) & (Pb[:, 2] <= hi[2]))
                if not np.any(m):
                    continue
                loc = np.nonzero(m)[0]
                blk = self.blocks[bi]
                Pm = Pb[loc]
                d0, g0 = pb.block_val_and_grad(blk, Pm)
                nrm = g0 / np.maximum(np.linalg.norm(g0, axis=1, keepdims=True), 1e-8)
                r_mac = pb.triplanar_relief(Pm, nrm, blk.phase_shift, self.bed_map, self.steep_map, self.tex_scale_macro)
                # relief on the joint edge: the groove edge wanders and chips by up to warp_macro
                dd = d0 - self.warp_macro * (r_mac - 0.5) * 2.0 * 0.5
                k = self.tier_of[bi]
                imp = dd < tier_best[k][loc]
                if np.any(imp):
                    tier_best[k][loc[imp]] = dd[imp]
                    tier_bi[k][loc[imp]] = bi
            for k in range(n_tiers):
                bi_k = tier_bi[k]
                ok = bi_k >= 0
                if not np.any(ok):
                    continue
                bsel = bi_k[ok]
                c = self.b_center[bsel]
                D[ok] += self.b_h[bsel] + np.sum((Pb[ok] - c) * self.b_tilt[bsel], axis=1)
                gw = self.t_gw[min(k, 2)]
                prof = np.clip(1.0 + tier_best[k][ok] / gw, 0.0, 1.0)
                prof = np.where(tier_best[k][ok] < 0.3, prof, 0.0)
                G[ok] = np.maximum(G[ok], np.minimum(self.b_gd[bsel], G_MAX) * prof)
                if want_bid and k == 0:
                    bid_out[b_idx[ok]] = bsel
            # a joint never cuts through to the edge of the modelled volume (thin rock at the front, back and top)
            Pg = Pb
            avail = np.minimum.reduce([Pg[:, 0] - GRID_LO[0], GRID_HI[0] - Pg[:, 0], GRID_HI[1] - Pg[:, 1], Pg[:, 2] - GRID_LO[2], GRID_HI[2] - Pg[:, 2]])
            G = np.minimum(G, np.maximum(avail - SURF_IN - 0.18, 0.0))
            fine_term = 0.0
            if fine:  # chips and steps at 0.5-8 cm, only visible through the bake's normals
                e = 0.02
                gx = (self.host(Pb + np.array([e, 0, 0], np.float32))[0] - self.host(Pb - np.array([e, 0, 0], np.float32))[0])
                gy = (self.host(Pb + np.array([0, e, 0], np.float32))[0] - self.host(Pb - np.array([0, e, 0], np.float32))[0])
                gz = (self.host(Pb + np.array([0, 0, e], np.float32))[0] - self.host(Pb - np.array([0, 0, e], np.float32))[0])
                nh = np.stack([gx, gy, gz], axis=1)
                nh /= np.maximum(np.linalg.norm(nh, axis=1, keepdims=True), 1e-8)
                r_f = pb.triplanar_relief(Pb, nh, np.zeros(3, np.float32), _FINE[0], _FINE[1], FINE_SCALE)
                fine_term = FINE_AMP * (r_f - 0.5) * 2.0
            f[b_idx] = base[b_idx] + rmb * (D + G + fine_term)
        f = np.minimum(f, P[:, 1].astype(np.float32))
        return (f, bid_out) if want_bid else f

    def eval_slab(self, P: np.ndarray) -> np.ndarray:
        return self.sdf(P)


# ---------------------------------------------------------------------------------------------------------------------------------
# bake worker (globals are set in main before the Pool forks)

_FIELD: StrataRockField | None = None
_VOL = _VOL_LO = _VOL_SP = None
_FINE = None  # (bed_map, steep_map) of the fine chip relief


def _eval_z_slab_worker(args):
    xs, ys, zs_slice = args
    X, Y, Z = np.meshgrid(xs, ys, zs_slice, indexing="ij")
    P = np.column_stack([X.ravel(), Y.ravel(), Z.ravel()])
    return _FIELD.eval_slab(P).reshape(len(xs), len(ys), len(zs_slice))


def _bake_chunk_worker(args):
    P0, N_lo = args
    fld = _FIELD
    p_lo = P0.min(axis=0) - 0.15
    p_hi = P0.max(axis=0) + 0.15
    active = [bi for bi in range(len(fld.blocks))
              if not (fld.b_hi[bi][0] < p_lo[0] or fld.b_lo[bi][0] > p_hi[0] or fld.b_hi[bi][1] < p_lo[1] or fld.b_lo[bi][1] > p_hi[1]
                      or fld.b_hi[bi][2] < p_lo[2] or fld.b_lo[bi][2] > p_hi[2])]

    def eval_local(P, return_bid=False, fine=True):
        return fld.sdf(P, fine=fine, want_bid=return_bid, active=active)

    def grad_local(P, eps):
        k = float(eps / np.sqrt(3.0))
        es = [np.array([k, -k, -k], np.float32), np.array([-k, -k, k], np.float32), np.array([-k, k, -k], np.float32), np.array([k, k, k], np.float32)]
        fs_ = [eval_local(P + e) for e in es]
        return sum(f[:, None] * e for f, e in zip(fs_, es)) / (4.0 * k * k)

    P = P0.copy()
    for _ in range(4):
        fv = eval_local(P)
        gv = grad_local(P, 0.008)
        gn = np.maximum(np.linalg.norm(gv, axis=1), 1e-6)
        step = np.clip(fv / gn, -0.03, 0.03)
        P = P - (gv / gn[:, None]) * step[:, None]
        drift = P - P0
        dlen = np.linalg.norm(drift, axis=1, keepdims=True)
        far = dlen[:, 0] > 0.06
        if np.any(far):
            P[far] = P0[far] + drift[far] * (0.06 / dlen[far])
    final_f = eval_local(P)
    clamped = (np.linalg.norm(P - P0, axis=1) > 0.059) | (np.abs(final_f) > 0.01)   # never reached the surface

    gv = grad_local(P, 0.006)  # 6 mm stencil: the fine chips (cm scale) stay in the normal
    n_hi = gv / np.maximum(np.linalg.norm(gv, axis=1, keepdims=True), 1e-8)
    ndot = np.sum(n_hi * N_lo, axis=1, keepdims=True)
    ndot_raw = ndot[:, 0].copy()
    # a baked normal far from the mesh's own normal comes from a texel whose projection landed on a neighbouring block or a joint wall (or never
    # reached the surface): blend it toward the mesh normal instead of letting it shade as speckle or a streak
    wgt = np.clip((ndot_raw - 0.45) / 0.30, 0.0, 1.0)
    wgt = wgt * wgt * (3.0 - 2.0 * wgt)
    wgt = np.where(clamped, np.minimum(wgt, 0.25), wgt)
    n_hi = n_hi * wgt[:, None] + N_lo * (1.0 - wgt[:, None])
    n_hi /= np.maximum(np.linalg.norm(n_hi, axis=1, keepdims=True), 1e-8)
    diag = np.stack([ndot_raw, clamped.astype(np.float32), wgt], axis=1).astype(np.float32)

    vol, v_lo, v_sp = _VOL, _VOL_LO, _VOL_SP
    occ = np.zeros(len(P), dtype=np.float32)
    for dist, wt in zip((0.025, 0.065, 0.14, 0.28, 0.48), (0.28, 0.26, 0.21, 0.15, 0.10)):
        q = ((P + n_hi * dist) - v_lo[None, :]) / v_sp[None, :]
        coords = np.vstack([np.clip(q[:, i], 0.0, vol.shape[i] - 1.001) for i in range(3)])
        fd = ndimage.map_coordinates(vol, coords, order=1, mode="nearest")
        occ += wt * np.clip((dist - fd) / dist, 0.0, 1.25)
    ao = np.clip(1.0 - 0.75 * occ, 0.22, 1.0)

    eps_c = 0.022
    kc = float(eps_c / np.sqrt(3.0))
    ce = [np.array([kc, -kc, -kc], np.float32), np.array([-kc, -kc, kc], np.float32), np.array([-kc, kc, -kc], np.float32), np.array([kc, kc, kc], np.float32)]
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

    edge_boost = np.clip((curv - 0.53) * 2.0, 0.0, 1.0)
    cleft_dust = np.clip((0.46 - curv) * 2.0, 0.0, 1.0)
    rough = np.clip(0.86 - 0.08 * edge_boost + 0.08 * cleft_dust - 0.04 * (blk_tone - 1.0), 0.72, 0.96)

    # albedo: a mid-dark grey-brown stone (R3's 5 % reflectance gave the screen light almost nothing to show), banded parallel to the beds
    sc = P @ fld.bed_normal * 2.3  # about one band per 0.43 m of bed thickness
    band = np.floor(sc)
    h = np.sin(band * 12.9898 + 4.1414) * 43758.5453
    bed_tone = 0.80 + 0.40 * (h - np.floor(h))
    frac = sc - band
    bed_edge = 0.82 + 0.18 * np.clip(np.minimum(frac, 1.0 - frac) * 9.0, 0.0, 1.0)  # darker where one bed meets the next
    base_lin = np.array([0.092, 0.096, 0.104], dtype=np.float32)  # neutral cool grey stone
    warm_lin = np.array([0.118, 0.119, 0.121], dtype=np.float32)
    mix_t = np.clip((blk_tone - 0.84) / 0.34, 0.0, 1.0)[:, None]
    rock_lin = ((1.0 - mix_t) * base_lin[None, :] + mix_t * warm_lin[None, :]) * (bed_tone * bed_edge)[:, None]
    calm_z = np.clip((P[:, 2] + 5.7) / 2.0, 0.0, 1.0)[:, None]
    rock_lin = rock_lin * (0.62 + 0.38 * calm_z)
    rock_lin *= (0.62 + 0.38 * ao[:, None]) * (1.0 + 0.14 * edge_boost[:, None])
    alb_srgb = np.clip(rock_lin, 0.0, 1.0) ** (1.0 / 2.2)
    return (n_hi.astype(np.float32), ao.astype(np.float32), rough.astype(np.float32), curv.astype(np.float32), alb_srgb.astype(np.float32), diag)


# ---------------------------------------------------------------------------------------------------------------------------------
# textures: tiling micro normal for the rock, tiled granite floor

def _periodic_fbm(res: int, hurst: float, k_min: float, k_max: float, rng) -> np.ndarray:
    fx = np.fft.fftfreq(res) * res
    kx, ky = np.meshgrid(fx, fx, indexing="xy")
    k = np.hypot(kx, ky)
    amp = np.where((k >= k_min) & (k <= k_max), np.maximum(k, 1.0) ** -(1.0 + hurst), 0.0)
    ph = rng.uniform(0.0, 2.0 * np.pi, (res, res))
    f = np.fft.ifft2(amp * (np.cos(ph) + 1j * np.sin(ph))).real
    return ((f - f.mean()) / max(f.std(), 1e-9)).astype(np.float32)


def _normal_from_height(h: np.ndarray, strength: float) -> np.ndarray:
    """Periodic height field (columns = +x/right, rows = down) to a glTF tangent-space normal image (+Y up in the image) as uint8."""
    gx = (np.roll(h, -1, axis=1) - np.roll(h, 1, axis=1)) * 0.5
    gy = (np.roll(h, -1, axis=0) - np.roll(h, 1, axis=0)) * 0.5  # d/d(row), rows go down
    n = np.stack([-gx * strength, gy * strength, np.ones_like(h)], axis=-1)  # +Y is up the image = against the row direction
    n /= np.linalg.norm(n, axis=-1, keepdims=True)
    return np.clip((n * 0.5 + 0.5) * 255.0 + 0.5, 0, 255).astype(np.uint8)


def _crisp(h: np.ndarray, steps: int = 7, mix: float = 0.55) -> np.ndarray:
    """Terrace a height field so it reads as cleavage steps with hard lips instead of soft noise."""
    lo, hi = np.percentile(h, 1.0), np.percentile(h, 99.0)
    u = np.clip((h - lo) / (hi - lo), 0.0, 1.0)
    q = np.floor(u * steps) / steps
    t = u * steps - np.floor(u * steps)
    q = q + (1.0 / steps) * np.clip((t - 0.78) * 4.5, 0.0, 1.0)  # a steep riser at the top of each terrace
    return (1.0 - mix) * u + mix * q


def make_fine_relief(seed: int, res: int = 256, k_max: float = 6.0) -> np.ndarray:
    """Periodic fracture relief in 0..1 for the bake-only chip pass (tile = 1/FINE_SCALE m). Band-limited to k_max cycles per tile
    (about 4 texels of the bake), because anything finer aliases into pepper noise in the baked normals; the sub-cm detail is the tiled
    micro normal in the shader. Ridged creases and terraced steps, low-passed after the terracing."""
    rng = np.random.default_rng(seed)
    base = _periodic_fbm(res, 0.8, 2.0, 4.0, rng)
    ridge = 1.0 - np.abs(_periodic_fbm(res, 0.7, 2.5, k_max, rng)) * 0.9
    h = _crisp(0.55 * base + 0.9 * ridge)
    fx = np.fft.fftfreq(res) * res
    kx, ky = np.meshgrid(fx, fx, indexing="xy")
    lp = np.clip(1.0 - (np.hypot(kx, ky) - k_max) / 2.0, 0.0, 1.0)
    h = np.fft.ifft2(np.fft.fft2(h) * lp).real
    return np.clip((h - h.min()) / (h.max() - h.min()), 0.0, 1.0).astype(np.float32)


def make_micro_normal(res: int = 1024, seed: int = 4242) -> np.ndarray:
    """Tiling fractured-stone micro relief (0.5 m tile, about 0.5 mm per texel): sharp creases, terraced chips, grit; no soft noise."""
    rng = np.random.default_rng(seed)
    h = _periodic_fbm(res, 0.85, 3.0, res / 3.0, rng)
    ridge = 1.0 - np.abs(_periodic_fbm(res, 0.75, 6.0, res / 5.0, rng)) * 0.9
    ridge = ridge ** 2
    grit = _periodic_fbm(res, 0.45, res / 10.0, res / 2.5, rng)
    height = _crisp(0.45 * h + 0.9 * ridge, steps=9, mix=0.6) * 2.0 + 0.10 * grit
    return _normal_from_height(height, 1.7 * res / 512.0)


def make_tile_floor(seed: int = 905, res: int = 1536, tile: float = 0.6, n_tiles: int = 3, grout: float = 0.008):
    """Dark diffuse granite tiles with a grout line and a bevel. One texture covers n_tiles x n_tiles tiles (1.8 m) and repeats.
    Returns (albedo, normal, orm) uint8 images and the repeat length in metres."""
    rng = np.random.default_rng(seed)
    period = tile * n_tiles
    mm = period / res
    yy, xx = np.meshgrid((np.arange(res) + 0.5) * mm, (np.arange(res) + 0.5) * mm, indexing="ij")
    ti, tj = np.floor(yy / tile).astype(int), np.floor(xx / tile).astype(int)
    fy, fx = yy - ti * tile, xx - tj * tile
    d_edge = np.minimum(np.minimum(fx, tile - fx), np.minimum(fy, tile - fy))  # metres to the nearest tile boundary
    hash_ = ((ti * 73856093) ^ (tj * 19349663)) & 0xFFFF
    tone = 0.86 + 0.28 * ((hash_ % 251) / 250.0)
    # profile: grout channel (half width = grout/2), then a rounded bevel up to the tile face over 5 mm
    half = grout / 2.0
    bevel = 0.005
    t = np.clip((d_edge - half) / bevel, 0.0, 1.0)
    height = -0.0016 * (1.0 - t * t * (3.0 - 2.0 * t))  # metres; the tile face is 0, the channel 1.6 mm down
    in_grout = d_edge < half
    # granite: speckled grain 1-3 mm, a soft mottled tone, and orange-peel micro relief on the face
    grain = _periodic_fbm(res, 0.3, res / 6.0, res / 2.2, rng)
    mottle = _periodic_fbm(res, 0.8, 2.0, 22.0, rng)
    face_relief = 0.00012 * _periodic_fbm(res, 0.8, 8.0, res / 3.0, rng)
    height = height + face_relief
    lin = 0.052 * tone * (1.0 + 0.10 * mottle + 0.16 * np.clip(grain, -2.5, 2.5) * 0.5)
    lin = np.where(in_grout | (d_edge < half + 0.0015), 0.085 * (1.0 + 0.06 * grain), lin)  # lighter grout, so the joints read against the dark stone
    alb = np.stack([lin * 0.97, lin * 0.99, lin * 1.03], axis=-1)
    alb_u8 = np.clip(np.clip(alb, 0, 1) ** (1.0 / 2.2) * 255.0 + 0.5, 0, 255).astype(np.uint8)
    # normal: height in metres over texel size mm
    n_img = _normal_from_height(height / mm, 1.0)
    rough = np.clip(0.52 + 0.10 * np.clip(grain, -2, 2) * 0.5 + 0.06 * ((hash_ % 97) / 96.0 - 0.5), 0.35, 0.75)
    rough = np.where(in_grout, 0.92, rough)
    orm = np.stack([np.where(in_grout, 0.55, 1.0), rough, np.zeros_like(rough)], axis=-1)
    orm_u8 = np.clip(orm * 255.0 + 0.5, 0, 255).astype(np.uint8)
    return alb_u8, n_img, orm_u8, period


# ---------------------------------------------------------------------------------------------------------------------------------

def main():
    global _FIELD, _VOL, _VOL_LO, _VOL_SP, _FINE
    ap = argparse.ArgumentParser()
    ap.add_argument("--variant", choices=list(VARIANTS), default="strata")
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent / "theater_r1"))
    ap.add_argument("--tris", type=int, default=130000)
    ap.add_argument("--res", type=int, default=4096, help="UV1 object-space normal bake resolution")
    ap.add_argument("--h", type=float, default=0.022, help="Marching cubes pitch in metres")
    ap.add_argument("--seed", type=int, default=2026)
    ap.add_argument("--preview", action="store_true", help="coarse, unbaked, plain-grey rock for macro judging (h=0.06, 60k tris)")
    ap.add_argument("--normal-format", choices=["png", "jpg"], default="jpg")
    ap.add_argument("--warp", type=float, default=0.06, help="block relief amplitude (m)")
    ap.add_argument("--base-inf", type=float, default=0.02, help="block outward inflation (m)")
    ap.add_argument("--tile-scale", type=float, default=1.2, help="scales the tabular tile sizes (bed thickness is tile/10)")
    ap.add_argument("--part", default="", help="i/n: build the grid and mesh, bake only chunks c %% n == i, save bake_part<i>.npz and mesh.npz, stop")
    ap.add_argument("--assemble", action="store_true", help="read mesh.npz and bake_part*.npz from --out and write the glb (no field evaluation)")
    ap.add_argument("--chunks", type=int, default=96, help="bake chunks (fixed so parts agree)")
    ap.add_argument("--workers", type=int, default=int(os.environ.get("CC_JOB_CPU", "6")))
    ap.add_argument("--energy", type=float, default=14.0, help="screen AreaLight3D energy written to the world (R3 shipped 1.0)")
    a = ap.parse_args()
    if a.preview:
        a.h, a.tris = 0.04, 70000

    t0 = time.time()
    out_dir = Path(a.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")

    n_blocks = 0
    raw_tris = 0
    if not a.assemble:
        _FIELD = StrataRockField(variant=a.variant, seed=a.seed, warp_macro=a.warp, base_inf=a.base_inf, tile_scale=a.tile_scale)
        r3._FIELD = _FIELD
        ft = make_fine_relief(seed=a.seed + 977)
        _FINE = (ft, ft)
        n_workers = max(1, a.workers)

        lo, hi = GRID_LO.copy(), GRID_HI.copy()
        nx, ny, nz = (int(np.ceil((hi[i] - lo[i]) / a.h)) + 1 for i in range(3))
        xs, ys, zs = (np.linspace(lo[i], hi[i], n, dtype=np.float32) for i, n in enumerate((nx, ny, nz)))
        print(f"SDF grid {nx}x{ny}x{nz} (h={a.h * 100:.1f} cm), {n_workers} workers")
        slab_sz = max(8, nz // (n_workers * 3))
        slabs = [(xs, ys, zs[z0:min(z0 + slab_sz, nz)]) for z0 in range(0, nz, slab_sz)]
        with Pool(n_workers) as pool:
            vol = np.concatenate(pool.map(_eval_z_slab_worker, slabs), axis=2)
        sp = (float(xs[1] - xs[0]), float(ys[1] - ys[0]), float(zs[1] - zs[0]))
        print(f"  SDF grid done ({time.time() - t0:.1f}s)")

        V, F, _, _ = marching_cubes(vol, level=0.0, spacing=sp)
        V = V.astype(np.float32) + lo[None, :]
        F = F.astype(np.int32)
        tri = V[F]
        fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        if float(np.mean(np.sum(fn * (np.array([0.0, 1.8, 0.0], np.float32)[None, :] - tri.mean(axis=1)), axis=1))) < 0.0:
            F = F[:, [0, 2, 1]]
        tri = V[F]
        fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        fn_u = fn / np.maximum(np.linalg.norm(fn, axis=1, keepdims=True), 1e-12)
        cent = tri.mean(axis=1)
        F = F[~((cent[:, 1] < 0.025) & (fn_u[:, 1] > 0.88))]
        V[np.abs(V[:, 1]) < 0.018, 1] = 0.0
        V, F = rb.weld_and_clean(V, F)
        raw_tris = len(F)
        V = taubin_smooth(V, F, iters=3, lam=0.33, mu=-0.35)
        v_s, f_s = V.astype(np.float32), F.astype(np.uint32)
        for _ in range(8):
            if len(f_s) <= a.tris:
                break
            red = min(0.85, 1.0 - a.tris / len(f_s))
            v_s, f_s = fs.simplify(v_s, f_s, target_reduction=red, agg=7)
            v_s, f_s = v_s.astype(np.float32), f_s.astype(np.uint32)
        V_lo, F_lo = rb.weld_and_clean(v_s.astype(np.float32), f_s.astype(np.int32))
        print(f"  rock mesh {raw_tris} -> {len(F_lo)} tris ({time.time() - t0:.1f}s)")
        tri = V_lo[F_lo]
        fn_raw = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        vn = np.zeros_like(V_lo)
        for c in range(3):
            np.add.at(vn, F_lo[:, c], fn_raw)
        vn /= np.maximum(np.linalg.norm(vn, axis=1, keepdims=True), 1e-12)

        n_blocks = len(_FIELD.blocks)

    g = Glb3(generator=f"prim-theater-r1-{a.variant}")
    fl_alb, fl_nrm, fl_orm, period = make_tile_floor(seed=a.seed + 7)
    t_fl_alb = g.texture(fl_alb, kind="jpg", quality=92)
    t_fl_nrm = g.texture(fl_nrm, kind="jpg", quality=93)
    t_fl_orm = g.texture(fl_orm, kind="jpg", quality=92)
    m_floor = g.material("Floor", base_tex=t_fl_alb, normal_tex=t_fl_nrm, normal_scale=1.0, orm_tex=t_fl_orm, rough=1.0, metal=0.0)
    X0f, X1f, Z0f, Z1f = -6.5, 7.5, -6.3, 6.9
    fpos = np.array([[X0f, 0, Z0f], [X0f, 0, Z1f], [X1f, 0, Z1f], [X1f, 0, Z0f]], np.float32)
    fuv = np.stack([(fpos[:, 0] - X0f) / period, (fpos[:, 2] - Z0f) / period], axis=1).astype(np.float32)  # metres over the repeat length
    fnrm = np.array([[0, 1, 0]] * 4, np.float32)
    fidx = np.array([[0, 1, 2], [0, 2, 3]], np.int32)
    meshes = []

    stats = {"variant": a.variant, "raw_tris": raw_tris, "rock_tris": 0, "preview": a.preview}
    if a.preview:
        vmapping = np.arange(len(V_lo))
        pos, nrm, idx = V_lo.astype(np.float32), vn.astype(np.float32), F_lo.astype(np.int32)
        m_rock = g.material("TheaterRock", base_factor=(0.2, 0.19, 0.18), rough=0.9, metal=0.0)
        meshes.append(("TheaterRock", g.mesh("TheaterRock", pos, nrm, idx, m_rock)))
        g.markup = {}
        stats["rock_tris"] = int(len(idx))
    else:
        if a.assemble:
            mz = np.load(out_dir / "mesh.npz")
            pos, nrm, uv, idx = mz["pos"], mz["nrm"], mz["uv"], mz["idx"]
            ys_uv, xs_uv, inv_order = mz["ys_uv"], mz["xs_uv"], mz["inv_order"]
            mask = np.zeros((a.res, a.res), bool)
            mask[ys_uv, xs_uv] = True
            raw_tris, n_blocks = int(mz["raw_tris"]), int(mz["n_blocks"])
            res_chunks = []
            allp = {}
            for f in sorted(out_dir.glob("bake_part*.npz")):
                z = np.load(f)
                for key in z.files:
                    cid, j6 = key[1:].split("_")
                    allp.setdefault(int(cid), {})[int(j6)] = z[key]
            for cid in sorted(allp):
                res_chunks.append(tuple(allp[cid][j6] for j6 in range(6)))
            stats["raw_tris"] = raw_tris
            print(f"  assembled {len(res_chunks)} chunks")
        else:
            vmapping, indices, uvs = xatlas.parametrize(V_lo, F_lo.astype(np.uint32))
            pos, nrm, uv, idx = V_lo[vmapping].astype(np.float32), vn[vmapping].astype(np.float32), uvs.astype(np.float32), indices.astype(np.int32)
            print(f"  xatlas UV1: {len(pos)} verts, {len(idx)} tris ({time.time() - t0:.1f}s)")
            tan_dummy = np.zeros((len(pos), 4), dtype=np.float32)
            tan_dummy[:, 0] = 1.0
            tan_dummy[:, 3] = 1.0
            rast = rb.rasterize_uv_attributes(pos, nrm, tan_dummy, uv, idx, res=a.res)
            mask = rast["mask"]
            ys_uv, xs_uv = np.nonzero(mask)
            P0, N_lo = rast["pos"][ys_uv, xs_uv], rast["nrm"][ys_uv, xs_uv]
            print(f"  baking {a.res}x{a.res} ({len(P0)} texels, coverage {mask.mean():.3f})")
            _VOL, _VOL_LO, _VOL_SP = vol, lo.copy(), np.array(sp, dtype=np.float32)
            order = np.argsort(P0[:, 2])
            inv_order = np.empty_like(order)
            inv_order[order] = np.arange(len(order))
            P0_s, N_s = P0[order], N_lo[order]
            n_chunks = a.chunks
            chunks = [(P0_s[(c * len(P0_s)) // n_chunks:((c + 1) * len(P0_s)) // n_chunks], N_s[(c * len(P0_s)) // n_chunks:((c + 1) * len(P0_s)) // n_chunks])
                      for c in range(n_chunks)]
            todo = [(c, ch) for c, ch in enumerate(chunks) if len(ch[0])]
            if a.part:
                pi, pn = (int(x) for x in a.part.split("/"))
                todo = [(c, ch) for c, ch in todo if c % pn == pi]
            with Pool(n_workers) as pool:
                outs = pool.map(_bake_chunk_worker, [ch for _, ch in todo])
            if a.part:
                np.savez(out_dir / f"bake_part{pi}.npz", **{f"c{c}_{j6}": o[j6] for (c, _), o in zip(todo, outs) for j6 in range(6)})
                np.savez(out_dir / "mesh.npz", pos=pos, nrm=nrm, uv=uv, idx=idx, ys_uv=ys_uv.astype(np.int32), xs_uv=xs_uv.astype(np.int32),
                         inv_order=inv_order, raw_tris=raw_tris, n_blocks=n_blocks)
                print(f"  part {pi}/{pn} saved ({time.time() - t0:.1f}s)")
                return
            res_chunks = outs
        cat = lambda i: np.concatenate([r[i] for r in res_chunks], axis=0)[inv_order]
        n_hi, ao, rough, curv, alb, diag = cat(0), cat(1), cat(2), cat(3), cat(4), cat(5)
        bake_diag = {"frac_ndot_lt_0.45": round(float((diag[:, 0] < 0.45).mean()), 4), "frac_ndot_lt_0.12": round(float((diag[:, 0] < 0.12).mean()), 4),
                     "frac_never_reached_surface": round(float(diag[:, 1].mean()), 4), "frac_blended_to_mesh_normal": round(float((diag[:, 2] < 0.99).mean()), 4)}
        print("  bake diagnostics (before the blend):", bake_diag)
        print(f"  bake done ({time.time() - t0:.1f}s)")

        def pack(vals, fill):
            img = np.full((a.res, a.res, 3), fill, dtype=np.float32)
            img[ys_uv, xs_uv] = vals
            return np.clip(rb.dilate_uv_image(img, mask, radius_px=12) * 255.0 + 0.5, 0, 255).astype(np.uint8)

        nrm_u8 = pack(np.clip(n_hi * 0.5 + 0.5, 0.0, 1.0), 0.5)
        orm_u8 = pack(np.stack([ao, rough, curv], axis=1), 0.5)
        alb_u8 = pack(alb, 0.16)
        t_rk_alb = g.texture(alb_u8, kind="jpg", quality=88)
        t_rk_nrm = g.texture(nrm_u8, kind=a.normal_format, quality=95)
        t_rk_orm = g.texture(orm_u8, kind="jpg", quality=85)
        t_micro = g.texture(make_micro_normal(), kind="jpg", quality=93)
        # no emissive texture: nothing in the rock glows. The shader's tex_emissive slot (glTF emissiveTexture) is the place for baked light later.
        m_rock = g.material("TheaterRock", base_tex=t_rk_alb, normal_tex=t_rk_nrm, normal_scale=1.0, orm_tex=t_rk_orm, rough=1.0, metal=0.0)
        meshes.append(("TheaterRock", g.mesh("TheaterRock", pos, nrm, idx, m_rock, uv=uv)))
        g.markup = {"TheaterRock": {
            "shader": "rock_fracture", "normal_space": "object", "macro_normal_scale": 1.0,
            "micro_normal_strength": 0.0, "micro_scale": 14.0,
            "micro_normal": t_micro, "micro_tile": 0.5, "micro_tile_strength": 0.55,
            "ao_strength": 0.90, "ao_light_affect": 0.70, "edge_sheen": 0.08, "baked_light_strength": 1.0}}
        stats.update(rock_tris=int(len(idx)), uv_coverage=round(float(mask.mean()), 3), ao_mean=round(float(ao.mean()), 3), res=a.res,
                     albedo_mean_srgb=round(float(alb.mean()), 3), bake_diag=bake_diag)
    meshes.append(("Floor", g.mesh("Floor", fpos, fnrm, fidx, m_floor, uv=fuv)))
    g.build(meshes, screen_light={"energy": a.energy, "range": 14.0}, ssr=True, ambient=(0.24, 0.24, 0.27), ambient_energy=0.16)
    glb_path = out_dir / f"theater_r1_{a.variant}{'_preview' if a.preview else ''}.glb"
    total = g.write(glb_path, f"TheaterR1{a.variant}")
    stats.update(glb_path=str(glb_path), glb_mb=round(total / 2**20, 2), blocks=n_blocks, floor_tile_m=0.6, floor_repeat_m=period,
                 screen_energy=a.energy, seconds=round(time.time() - t0, 1))
    (out_dir / f"theater_r1_{a.variant}{'_preview' if a.preview else ''}.json").write_text(json.dumps(stats, indent=2))
    print(f"wrote {glb_path} ({stats['glb_mb']} MB, rock {stats['rock_tris']} tris) in {stats['seconds']}s")


if __name__ == "__main__":
    main()
