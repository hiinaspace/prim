#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Theater rock, round 3: one stepped shell of dipping tabular strata, lichen grown into the rock in the same shader pass.

Macro: the R3 cave host wall (walls and vault down to the level floor) is pushed back per bed and per slab, so the wall itself is a staircase
of dipping beds (the early 8A/iteration-3 strata look), with no backing surface behind the beds: every visible surface is a bed face, a riser
between beds, or a joint wall. The bed planes are oblique to the room (apparent dip `--dip-side` on the side walls, `--dip-front` on the screen
and back walls), so the beds cross every wall at an angle. Beds are 0.10-0.95 m thick (a few massive 1-1.6 m beds), cut into 1.4-4.5 m slabs
by two joint sets; each bed has its own recess and wedge (sawtooth profile), each slab a small extra offset; partings and joints are V grooves.
Meso/micro: the bake evaluates the same field at every texel (object-space normal at 4096, AO, curvature), plus laminations parallel to the
bedding and fine chips that exist only in the bake. Albedo varies per bed (lithology bands) and per slab.
Lichen: a growth mask on UV1 (crevice AO, joints, ledge treads, low-frequency patches), used by the rock shader's lichen layer
(client/world/rock_shader.gd) with a triplanar 0.5 mm/texel crust tile, so the crust is on the rock mesh itself, not a second mesh or cards.

  uv run worlds/grown-theater/theater_r3/build_rock_r3.py --variant a --out OUT           # full build (cluster: --workers $CC_JOB_CPU)
  uv run worlds/grown-theater/theater_r3/build_rock_r3.py --variant a --preview --out OUT # coarse unbaked mesh for macro judging
"""
from __future__ import annotations

import argparse
import json
import os
import sys
import time
from multiprocessing import Pool
from pathlib import Path

import numpy as np
import fast_simplification as fs
import xatlas
from skimage.measure import marching_cubes

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent / "vines_r1"))
sys.path.insert(0, str(HERE.parent / "theater_r2"))
import rock_bake as rb  # noqa: E402
import build_theater_r3 as r3  # noqa: E402
from build_theater_r2 import make_theater_chamber, taubin_smooth  # noqa: E402
from build_theater_r1 import make_tile_floor, make_micro_normal, make_fine_relief  # noqa: E402
import paris_blocks as pb  # noqa: E402
FINE_AMP = 0.003
from glb3_out import Glb3  # noqa: E402
from build_r2 import lichen_tile  # noqa: E402

VARIANTS = {
    # apparent dip on the side walls, on the screen/back walls (degrees), mean bed thickness (m)
    "a": dict(dip_side=24.0, dip_front=17.0, bed=0.34),
    "b": dict(dip_side=36.0, dip_front=26.0, bed=0.30),
}
SURF_IN = 0.10
GRID_LO = np.array([-6.45, -0.08, -6.85], np.float32)
GRID_HI = np.array([7.45, 6.25, 6.85], np.float32)
# screen rectangle (the screen hangs on the front wall here); the rock keeps a calm frame around it
SCR_X, SCR_Y0, SCR_Y1, SCR_Z = 2.35, 0.45, 3.15, -5.95


def smoothstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def plane_noise(seed, n, kmin, kmax):
    r = np.random.default_rng(seed)
    d = r.normal(size=(n, 3))
    d /= np.linalg.norm(d, axis=1, keepdims=True)
    k = (d * r.uniform(kmin, kmax, size=(n, 1)) * 2 * np.pi).astype(np.float32)
    ph = r.uniform(0, 2 * np.pi, size=n).astype(np.float32)
    return lambda p: (np.sin(p @ k.T + ph).sum(1) / np.sqrt(n / 2.0)).astype(np.float32)


def _smin(a, b, k):
    h = np.clip(0.5 + 0.5 * (b - a) / k, 0.0, 1.0)
    return b + (a - b) * h - k * h * (1.0 - h)


def _hash(*ints):
    h = np.uint64(1469598103934665603)
    out = np.full(np.broadcast(*ints).shape, h, np.uint64)
    for v in ints:
        out = (out ^ (np.asarray(v).astype(np.int64).astype(np.uint64) + np.uint64(0x9E3779B97F4A7C15))) * np.uint64(1099511628211)
        out ^= out >> np.uint64(29)
    return (out >> np.uint64(11)).astype(np.float64) / float(1 << 53)


class StrataShell:
    def __init__(self, variant="a", seed=2031, union=False, fine_amp=None, fine_kmax=6.0, wide_grooves=None, hard=False, calm_faces=False):
        cfg = VARIANTS[variant]
        self.host_src = r3.FullCaveRockField.__new__(r3.FullCaveRockField)
        self.host_src.ch = make_theater_chamber()
        a_s, a_f = np.radians(cfg["dip_side"]), np.radians(cfg["dip_front"])
        n = np.array([-np.tan(a_f), 1.0, np.tan(a_s)], np.float64)
        self.n = (n / np.linalg.norm(n)).astype(np.float32)
        u = np.cross([0.0, 1.0, 0.0], self.n)
        self.u = (u / np.linalg.norm(u)).astype(np.float32)
        self.v = np.cross(self.n, self.u).astype(np.float32)
        rng = np.random.default_rng(seed)
        th = np.exp(rng.normal(np.log(cfg["bed"]), 0.45, size=400)).clip(0.10, 0.95)
        massive = rng.random(400) < 0.08
        th[massive] = rng.uniform(1.0, 1.6, size=massive.sum())
        self.bounds = (np.concatenate([[0.0], np.cumsum(th)]) - 14.0).astype(np.float32)
        nb = len(th)
        self.th = th.astype(np.float32)
        self.d_bed = np.clip(rng.normal(0.10, 0.11, nb), -0.06, 0.38).astype(np.float32)
        self.d_bed[massive] = rng.uniform(-0.06, 0.04, size=massive.sum())  # massive beds stand proud
        self.beta = rng.uniform(0.0, 0.75, nb).astype(np.float32)             # how far a bed's faces turn toward the bedding plane
        self.btilt = rng.normal(size=(nb, 3)).astype(np.float32) * 0.10       # a bed-wide facet tilt
        self.L = rng.uniform(1.0, 3.0, nb).astype(np.float32)
        self.Lph = rng.uniform(0, 5, nb).astype(np.float32)
        self.M = rng.uniform(1.1, 2.6, nb).astype(np.float32)
        self.Mph = rng.uniform(0, 5, nb).astype(np.float32)
        self.g_bed = (rng.uniform(0.03, 0.10, nb) * np.where(rng.random(nb) < 0.18, 2.0, 1.0)).astype(np.float32)
        pal = np.array([[1.0, 1.0, 1.0], [0.95, 0.99, 1.05], [1.07, 1.02, 0.93], [0.92, 0.98, 0.93], [1.02, 0.98, 0.98]], np.float32)
        self.bed_rgb = (pal[rng.integers(0, len(pal), nb)] * rng.uniform(0.72, 1.28, (nb, 1))).astype(np.float32)
        self.lam_ph = rng.uniform(0, 2 * np.pi, (nb, 3)).astype(np.float32)
        self.lam_amp = rng.uniform(0.2, 1.0, nb).astype(np.float32)
        self.w_bed = plane_noise(seed + 1, 8, 0.12, 0.45)     # bed bending (m of s)
        self.w_edge = plane_noise(seed + 2, 10, 2.0, 6.0)     # ragged bed and joint edges
        # r3t-c: the edge warp also bends the box faces, and where a box face is the exposed surface (a riser seen at a grazing angle)
        # 2 cm at 17-50 cm wavelength tilts it by up to ~30 degrees: an egg-crate of dimples. Calm faces: 1.5 cm at 0.7-2 m, no s warp.
        self.calm_faces = calm_faces
        if calm_faces:
            self.w_edge = plane_noise(seed + 4, 8, 0.5, 1.5)
        self.e_uv, self.e_s = (0.015, 0.0) if calm_faces else (0.02, 0.005)
        self.w_chip = plane_noise(seed + 3, 12, 8.0, 30.0)    # (unused since r3s: a sum of 12 plane waves reads as a woven hatch)
        self.fine_map = make_fine_relief(seed=seed + 977, k_max=fine_kmax)
        self.union = union
        self.hard = hard
        self.diag = False
        self.wide_grooves = union if wide_grooves is None else wide_grooves
        self.fine_amp = FINE_AMP if fine_amp is None else fine_amp
        self.lam_l = rng.uniform(0.045, 0.095, nb).astype(np.float32)        # lamination spacing per bed

    def relief_mask(self, P):
        x, y, z = P[:, 0], P[:, 1], P[:, 2]
        dx = np.maximum(np.abs(x) - SCR_X, 0.0)
        dy = np.maximum(np.maximum(SCR_Y0 - y, y - SCR_Y1), 0.0)
        dz = np.maximum(z - SCR_Z, 0.0)
        d = np.sqrt(dx * dx + dy * dy + dz * dz)
        return (0.16 + 0.84 * smoothstep(0.12, 0.95, d)).astype(np.float32)

    def _planes(self, ib, jub, jvb):
        """Facet plane of block (bed ib, joint cells jub, jvb): point Cs, normal nf (into the room), setback Db."""
        s_c = self.bounds[ib] + 0.5 * self.th[ib]
        u_c = (jub + 0.5) * self.L[ib] - self.Lph[ib]
        v_c = (jvb + 0.5) * self.M[ib] - self.Mph[ib]
        C0 = (s_c[:, None] * self.n[None] + u_c[:, None] * self.u[None] + v_c[:, None] * self.v[None]).astype(np.float32)
        hf = lambda X: -self.host_src.wall_ceil_sdf(X[:, 0], X[:, 1], X[:, 2])
        f0 = hf(C0)
        gr = np.stack([(hf(C0 + np.array(dd, np.float32)) - f0) / 0.05 for dd in ((0.05, 0, 0), (0, 0.05, 0), (0, 0, 0.05))], 1)
        gn = gr / np.maximum(np.linalg.norm(gr, axis=1, keepdims=True), 1e-4)
        Cs = C0 - np.clip(f0 / np.maximum(np.linalg.norm(gr, axis=1), 1e-3), -3.0, 3.0)[:, None] * gn
        nb_t = self.n[None] - np.sum(self.n[None] * gn, 1, keepdims=True) * gn
        nb_t *= np.sign(np.sum(self.n[None] * gn, 1, keepdims=True) + 1e-6)
        hb = np.stack([_hash(ib, jub, jvb, 7 + k) for k in range(3)], 1).astype(np.float32) - 0.5
        nf = gn + self.beta[ib, None] * nb_t + self.btilt[ib] + hb * 0.16
        nf /= np.maximum(np.linalg.norm(nf, axis=1, keepdims=True), 1e-6)
        Db = self.d_bed[ib] + (_hash(ib, jub, jvb, 1).astype(np.float32) - 0.45) * 0.10
        return Cs.astype(np.float32), nf.astype(np.float32), Db.astype(np.float32)

    def _union(self, Q, s, e, surf=0.0):
        """r3t: the rock as a union of blocks, each = its (s, u, v) box intersected with the half-space behind its facet plane, over the
        block containing Q and its six neighbours (next bed up/down at the same u, v; next joint cell either way). The field is then
        continuous across block boundaries (the r3/r3s field jumped there, and marching cubes turned each jump into voxel stair-steps),
        with soft convex edges (smooth max, 1.5 cm) and small fillets (smooth min, 0.8 cm)."""
        nbed = len(self.th)
        i0 = np.clip(np.searchsorted(self.bounds, s, side="right") - 1, 0, nbed - 1)
        cand = []
        for di, du, dv in ((0, 0, 0), (1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)):
            ic = np.clip(i0 + di, 0, nbed - 1)
            pu = Q @ self.u + self.e_uv * e + self.Lph[ic]
            pv = Q @ self.v - self.e_uv * e + self.Mph[ic]
            ju = np.floor(pu / self.L[ic]) + du
            jv = np.floor(pv / self.M[ic]) + dv
            cand.append((ic, ju, jv, pu, pv))
        keys = np.concatenate([c[0].astype(np.int64) * 1000003 + (c[1].astype(np.int64) + 5000) * 10007 + (c[2].astype(np.int64) + 5000) for c in cand])
        uk, inv = np.unique(keys, return_inverse=True)
        first = np.zeros(len(uk), np.int64)
        first[inv] = np.arange(len(keys))
        allc = [np.concatenate([c[k] for c in cand]) for k in range(3)]
        Cs, nf, Db = self._planes(allc[0][first], allc[1][first], allc[2][first])
        n = len(Q)
        fu = None
        fks, terms = [], []
        for k, (ic, ju, jv, pu, pv) in enumerate(cand):
            ii = inv[k * n:(k + 1) * n]
            fpl = np.sum((Q - Cs[ii]) * nf[ii], 1) + Db[ii] + surf
            q = np.stack([np.abs(s - (self.bounds[ic] + 0.5 * self.th[ic])) - 0.5 * self.th[ic],
                          np.abs(pu - (ju + 0.5) * self.L[ic]) - 0.5 * self.L[ic],
                          np.abs(pv - (jv + 0.5) * self.M[ic]) - 0.5 * self.M[ic]], 1)
            q = q - 0.03  # boxes overlap 3 cm, so the faces between buried blocks are solid by a margin, not by a hair
            fbox = np.linalg.norm(np.maximum(q, 0), axis=1) + np.minimum(q.max(1), 0)
            # joints and bed partings: a chamfer where the block's box meets its facet, so neighbouring blocks part in a V at the surface
            # and nowhere inside the rock (an additive groove opened slots of air along buried box faces)
            hc = _hash(ic, ju, jv, 11).astype(np.float32)
            cham = (fbox + fpl) * 0.7071 + (0.035 + 0.05 * hc * hc + np.where(hc > 0.88, 0.04, 0.0))
            side = np.maximum(fbox, cham)
            if self.hard:  # r3t-h: hard intersection and union; only the chamfer itself bevels the edge
                fk = np.maximum(side, fpl)
                fu = fk if fu is None else np.minimum(fu, fk)
            else:
                fk = -_smin(-side, -fpl, 0.015)
                fu = fk if fu is None else _smin(fu, fk, 0.008)
            if self.diag:
                fks.append(fk)
                terms.append(np.where(fpl >= side, 0, np.where(cham > fbox, 2, 1)))  # 0 facet plane, 1 box face, 2 chamfer
            if k == 0:
                nf_self, fpl_self = nf[ii], fpl
        if self.diag:
            fks, terms = np.stack(fks, 1), np.stack(terms, 1)
            kmin = np.argmin(fks, 1)
            srt = np.sort(fks, 1)
            self.union_diag = dict(term=terms[np.arange(n), kmin], winner=kmin, n_near=(fks < srt[:, :1] + 0.01).sum(1),
                                   gap=srt[:, 1] - srt[:, 0], side_gap=np.abs(fks[np.arange(n), kmin]))
        return fu, nf_self, fpl_self

    def eval(self, P, fine=False, extra=False):
        """f > 0 in the room, f < 0 in rock. extra: also (bed index, joint groove depth G normalised, slab hash)."""
        P = P.astype(np.float32)
        f_host = (-self.host_src.wall_ceil_sdf(P[:, 0], P[:, 1], P[:, 2])).astype(np.float32)
        rm = self.relief_mask(P)
        f = f_host.copy()
        # r3t: the band must be wider than the deepest recess (0.9 m); at 0.9 a fully recessed facet sat exactly on the band edge, where
        # the field jumps back to the host, and marching cubes terraced the whole facet
        band = np.abs(f_host) < (1.5 if self.union else 0.9)
        J = np.zeros(len(P), np.float32)
        bi_out = np.zeros(len(P), np.int32)
        hs_out = np.zeros(len(P), np.float32)
        if np.any(band):
            Q = P[band]
            e = self.w_edge(Q)
            s = Q @ self.n + 0.12 * self.w_bed(Q) + self.e_s * e
            i = np.clip(np.searchsorted(self.bounds, s, side="right") - 1, 0, len(self.th) - 1)
            a = s - self.bounds[i]
            t = self.th[i]
            pu = Q @ self.u + self.e_uv * e + self.Lph[i]
            pv = Q @ self.v - self.e_uv * e + self.Mph[i]
            ju = np.floor(pu / self.L[i])
            jv = np.floor(pv / self.M[i])
            eu = np.minimum(pu - ju * self.L[i], (ju + 1) * self.L[i] - pu)
            ev = np.minimum(pv - jv * self.M[i], (jv + 1) * self.M[i] - pv)
            es = np.minimum(a, t - a)
            h1 = _hash(i, ju, jv, 1).astype(np.float32)
            h3 = _hash(i, ju, 3).astype(np.float32)
            h4 = _hash(i, jv, 4).astype(np.float32)
            # one plane per block (bed x joint box): fitted to the host wall at the block centre, turned toward the bedding plane by the
            # bed's beta, tilted a little per bed and per block, and set back by the bed's recess. Planes, not the curved host, so the
            # faces are flat facets and the steps between neighbours are risers.
            key = (i.astype(np.int64) * 1000003 + (ju.astype(np.int64) + 5000) * 10007 + (jv.astype(np.int64) + 5000))
            uk, inv = np.unique(key, return_inverse=True)
            first = np.zeros(len(uk), np.int64)
            first[inv] = np.arange(len(key))
            ib, jub, jvb = i[first], ju[first], jv[first]
            Cs, nf, Db = self._planes(ib, jub, jvb)
            if self.union:
                f_plane, nf_q, fpl_s = self._union(Q, s, e, surf=SURF_IN)
                if self.diag:
                    self.diag_band = np.nonzero(band)[0]
                # well behind its own facet the rock is solid whatever the box faces say (otherwise the union is only as deep as the
                # distance to the nearest box face, and any offset opens sheets of air along the box faces inside the rock)
            else:
                f_plane = np.sum((Q - Cs[inv]) * nf[inv], 1) + Db[inv]
                nf_q = nf[inv]
            D = f_plane - f_host[band]
            gu = (0.025 + 0.09 * h3) * np.where(h3 > 0.86, 2.0, 1.0)
            gv = (0.02 + 0.07 * h4) * np.where(h4 > 0.9, 2.0, 1.0)
            if self.wide_grooves:
                # r3t: a V no steeper than 3:1 and at least 4.5 cm wide each side, so marching cubes at 2.5 cm samples it (the 2.2-2.8 cm
                # slots up to 20 cm deep fell between voxels and came out as stair-steps along every joint)
                gb = self.g_bed[i]
                G = np.maximum.reduce([gb * np.clip(1 - es / np.maximum(0.045, gb / 3), 0, 1),
                                       gu * np.clip(1 - eu / np.maximum(0.045, gu / 3), 0, 1),
                                       gv * np.clip(1 - ev / np.maximum(0.045, gv / 3), 0, 1)])
            else:
                G = np.maximum.reduce([self.g_bed[i] * np.clip(1 - es / 0.022, 0, 1),
                                       gu * np.clip(1 - eu / 0.028, 0, 1),
                                       gv * np.clip(1 - ev / 0.024, 0, 1)])
            avail = np.minimum.reduce([Q[:, 0] - GRID_LO[0], GRID_HI[0] - Q[:, 0], GRID_HI[1] - Q[:, 1], Q[:, 2] - GRID_LO[2], GRID_HI[2] - Q[:, 2]])
            raw_d = D if self.union else SURF_IN + D
            J_src = G
            if self.union:  # the union field cuts its joints itself (chamfers); G only marks them for the albedo and lichen
                G = np.zeros_like(G)
            self.last_clamped = np.zeros(len(P), bool)
            self.last_clamped[np.nonzero(band)[0]] = (raw_d < -0.32) | (raw_d > 0.9)  # surface falls back to the curved host here
            self.last_lo = np.zeros(len(P), bool)
            self.last_lo[np.nonzero(band)[0]] = raw_d < -0.32
            tot = np.minimum(np.clip(raw_d, -0.32, 0.9) + G, np.maximum(avail - 0.18, 0.0))
            fine_t = 0.0
            if fine:
                # laminations: a small step every 4.5-9.5 cm (and a finer one) parallel to the bedding, so the beds read as layered close up
                # r3s: laminations as a smooth wave at 4.5-9.5 cm (6+ texels per period; the 2.3 cm sawtooth aliased into a hatch) and
                # r1's band-limited stone relief (min wavelength about 4 cm), projected on the block's own facet normal so it has no seams
                lam = 0.0011 * np.sin(2 * np.pi * (s / self.lam_l[i] + self.lam_ph[i, 0])) * self.lam_amp[i]
                rel = pb.triplanar_relief(Q, np.abs(nf_q), np.zeros(3, np.float32), self.fine_map, self.fine_map, 4.0)
                fine_t = lam + self.fine_amp * (rel - 0.5) * 2.0
            f[band] = f_host[band] + rm[band] * (tot + fine_t)
            J[band] = J_src / np.maximum(0.06, 1e-3)
            bi_out[band] = i
            hs_out[band] = h1
        f = np.minimum(f, P[:, 1])
        if extra:
            return f, np.clip(J, 0, 1), bi_out, hs_out
        return f


_F: StrataShell | None = None


def _slab_worker(args):
    xs, ys, zs = args
    X, Y, Z = np.meshgrid(xs, ys, zs, indexing="ij")
    P = np.stack([X.ravel(), Y.ravel(), Z.ravel()], 1).astype(np.float32)
    return _F.eval(P).reshape(len(xs), len(ys), len(zs))


def _grad(fun, P, eps):
    g = np.zeros_like(P)
    f0 = fun(P)
    lap = np.zeros(len(P), np.float32)
    for ax in range(3):
        d = np.zeros(3, np.float32)
        d[ax] = eps
        fp, fm = fun(P + d), fun(P - d)
        g[:, ax] = (fp - fm) / (2 * eps)
        lap += (fp + fm - 2 * f0) / (eps * eps)
    return f0, g, lap


def _bake_worker(args):
    P0, N0 = args
    F = _F
    coarse = lambda Q: F.eval(Q)
    f0, g0, _ = _grad(coarse, P0, 0.010)
    gl = np.maximum(np.linalg.norm(g0, axis=1, keepdims=True), 1e-4)
    step = np.clip(f0[:, None] / gl, -0.02, 0.02)
    P1 = P0 - step * g0 / gl
    f1, g1, lap = _grad(coarse, P1, 0.012)
    fine = lambda Q: F.eval(Q, fine=True)
    _, gf, _ = _grad(fine, P1, 0.004)
    gm = np.linalg.norm(gf, axis=1, keepdims=True)
    n = gf / np.maximum(gm, 1e-6)
    # a gradient far from unit length straddles a facet step or joint (the field jumps there): use the mesh normal instead of a random one
    ok = smoothstep(3.0, 1.8, gm[:, 0]) * smoothstep(0.25, 0.5, gm[:, 0])
    n = n * ok[:, None] + N0 * (1 - ok[:, None])
    n /= np.maximum(np.linalg.norm(n, axis=1, keepdims=True), 1e-6)
    ndot = np.sum(n * N0, axis=1)
    bl = smoothstep(0.05, 0.35, ndot)[:, None]
    n = n * bl + N0 * (1 - bl)
    n /= np.maximum(np.linalg.norm(n, axis=1, keepdims=True), 1e-6)
    ao = np.ones(len(P0), np.float32)
    for d, w in ((0.03, 0.30), (0.08, 0.30), (0.18, 0.25), (0.40, 0.20)):
        fa = F.eval(P1 + n * d)
        ao -= w * np.clip((d - fa) / d, 0, 1)
    ao = np.clip(ao, 0.0, 1.0)
    _, J, bi, hs = F.eval(P1, extra=True)
    curv = np.clip(0.5 - 0.012 * lap, 0.0, 1.0)  # convex rock edges (f is positive in the room) > 0.5
    return n.astype(np.float32), ao.astype(np.float32), curv.astype(np.float32), J, bi, hs, P1.astype(np.float32)


def _xatlas_chunk(args):
    V, F, res = args
    po = xatlas.PackOptions()
    po.padding = 3
    po.resolution = res
    atl = xatlas.Atlas()
    atl.add_mesh(V, F)
    atl.generate(pack_options=po)
    return atl[0]


def tiled_unwrap(V, F, res, workers, grid=4):
    """xatlas packs thousands of small strata charts very slowly, so the mesh is cut into grid*grid spatially coherent groups of equal area
    (Morton order of the triangle centroids), each unwrapped on its own in parallel into one tile of the atlas. Texel density stays uniform."""
    tri = V[F]
    c = tri.mean(1)
    q = ((c - c.min(0)) / (np.ptp(c, 0).max() + 1e-6) * 1023).astype(np.uint64)
    code = np.zeros(len(F), np.uint64)
    for bit in range(10):
        for ax in range(3):
            code |= ((q[:, ax] >> np.uint64(bit)) & np.uint64(1)) << np.uint64(3 * bit + ax)
    order = np.argsort(code)
    ar = 0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)[order]
    cum = np.cumsum(ar) / ar.sum()
    n = grid * grid
    grp = np.minimum((cum * n).astype(np.int64), n - 1)
    tile = res // grid
    jobs, maps = [], []
    for k in range(n):
        fk = F[order[grp == k]]
        uvi, inv = np.unique(fk.ravel(), return_inverse=True)
        jobs.append((V[uvi].astype(np.float32), inv.reshape(-1, 3).astype(np.uint32), tile))
        maps.append(uvi)
    with Pool(workers) as pool:
        outs = pool.map(_xatlas_chunk, jobs)
    vm_all, ind_all, uv_all, off = [], [], [], 0
    m = 4.0 / res
    for k, ((vm, ind, uv), uvi) in enumerate(zip(outs, maps)):
        tx, ty = k % grid, k // grid
        uv2 = np.empty_like(uv)
        uv2[:, 0] = (tx + m * grid + uv[:, 0] * (1 - 2 * m * grid)) / grid
        uv2[:, 1] = (ty + m * grid + uv[:, 1] * (1 - 2 * m * grid)) / grid
        vm_all.append(uvi[vm])
        ind_all.append(ind.astype(np.int64) + off)
        uv_all.append(uv2)
        off += len(vm)
    return np.concatenate(vm_all), np.concatenate(ind_all), np.concatenate(uv_all).astype(np.float32)


def wall_of(c, lo, hi):
    d = np.stack([c[:, 0] - lo[0], c[:, 2] - lo[2], hi[0] - c[:, 0], hi[2] - c[:, 2]], 1)
    w = np.argmin(d, 1)
    w[c[:, 1] > 3.4] = 4
    return w


WALLS = ["left", "screen", "right", "back", "ceiling"]


def main():
    global _F
    ap = argparse.ArgumentParser()
    ap.add_argument("--variant", choices=list(VARIANTS), default="a")
    ap.add_argument("--out", required=True)
    ap.add_argument("--h", type=float, default=0.025)
    ap.add_argument("--tris", type=int, default=160000)
    ap.add_argument("--res", type=int, default=4096)
    ap.add_argument("--mask-res", type=int, default=2048)
    ap.add_argument("--lichen", type=float, default=0.06, help="fraction of the rock area inside a lichen patch")
    ap.add_argument("--no-lichen", action="store_true")
    ap.add_argument("--energy", type=float, default=14.0)
    ap.add_argument("--preview", action="store_true")
    ap.add_argument("--union", action="store_true", help="r3t: continuous union-of-blocks field (no stair-steps at block boundaries)")
    ap.add_argument("--calm-faces", action="store_true", help="r3t-c: box faces bent 1.5 cm at 0.7-2 m, not 2 cm at 17-50 cm (exposed risers read as dimples)")
    ap.add_argument("--hard", action="store_true", help="r3t-h: hard max/min in the union (the smooth min left rounded pits); only the chamfers bevel")
    ap.add_argument("--fine-amp", type=float, default=None)
    ap.add_argument("--fine-kmax", type=float, default=6.0, help="stone relief band limit, cycles per 25 cm tile")
    ap.add_argument("--taubin", type=int, default=1)
    ap.add_argument("--tag", default="")
    ap.add_argument("--mesh-from", default="", help="re-bake on the rock mesh and UVs of an earlier r3 glb (same shell, new textures)")
    ap.add_argument("--chart-cost", type=float, default=6.0, help="xatlas max chart cost (higher: fewer, larger charts, faster packing)")
    ap.add_argument("--workers", type=int, default=int(os.environ.get("CC_JOB_CPU", "6")))
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    t0 = time.time()
    _F = StrataShell(a.variant, union=a.union, fine_amp=a.fine_amp, fine_kmax=a.fine_kmax, hard=a.hard, calm_faces=a.calm_faces)
    if a.mesh_from:
        sys.path.insert(0, str(HERE.parent / 'vines_r1'))
        from glbread import load_rock
        rk = load_rock(a.mesh_from)
        mesh_in = (rk['pos'].astype(np.float32), rk['nrm'].astype(np.float32), rk['uv'].astype(np.float32), rk['idx'].reshape(-1, 3).astype(np.int32))
        tri = mesh_in[0][mesh_in[3].reshape(-1, 3)]
        area = float(0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1).sum())
        raw_tris = 0
        print(f'  mesh from {a.mesh_from}: {len(tri)} tris, {area:.0f} m2', flush=True)
    else:
        mesh_in = None
        h = 0.06 if a.preview else a.h
        nx, ny, nz = (int(np.ceil((GRID_HI[k] - GRID_LO[k]) / h)) + 1 for k in range(3))
        xs, ys, zs = (np.linspace(GRID_LO[k], GRID_HI[k], n, dtype=np.float32) for k, n in enumerate((nx, ny, nz)))
        print(f"grid {nx}x{ny}x{nz} h={h}", flush=True)
        sl = max(4, nz // (a.workers * 4))
        with Pool(a.workers) as pool:
            parts = pool.map(_slab_worker, [(xs, ys, zs[z0:z0 + sl]) for z0 in range(0, nz, sl)])
        vol = np.concatenate(parts, axis=2)
        print(f"  field {time.time() - t0:.0f}s", flush=True)
        sp = (float(xs[1] - xs[0]), float(ys[1] - ys[0]), float(zs[1] - zs[0]))
        V, F, _, _ = marching_cubes(vol, level=0.0, spacing=sp)
        V = (V + GRID_LO[None]).astype(np.float32)
        F = F.astype(np.int32)
        tri = V[F]
        fn = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        if float(np.mean(np.sum(fn * (np.array([0.0, 1.8, 0.0], np.float32) - tri.mean(1)), 1))) < 0:
            F = F[:, [0, 2, 1]]
            fn = -fn
        fnu = fn / np.maximum(np.linalg.norm(fn, axis=1, keepdims=True), 1e-12)
        keep = ~((tri.mean(1)[:, 1] < 0.025) & (fnu[:, 1] > 0.88))
        F = F[keep]
        V[np.abs(V[:, 1]) < 0.018, 1] = 0.0
        V, F = rb.weld_and_clean(V, F)
        raw_tris = len(F)
        V = taubin_smooth(V, F, iters=a.taubin, lam=0.33, mu=-0.35) if a.taubin > 0 else V
        tris = 60000 if a.preview else a.tris
        v_s, f_s = V.astype(np.float32), F.astype(np.uint32)
        for _ in range(8):
            if len(f_s) <= tris:
                break
            v_s, f_s = fs.simplify(v_s, f_s, target_reduction=min(0.85, 1.0 - tris / len(f_s)), agg=7)
            v_s, f_s = v_s.astype(np.float32), f_s.astype(np.uint32)
        V_lo, F_lo = rb.weld_and_clean(v_s.astype(np.float32), f_s.astype(np.int32))
        tri = V_lo[F_lo]
        fr = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        vn = np.zeros_like(V_lo)
        for c in range(3):
            np.add.at(vn, F_lo[:, c], fr)
        vn /= np.maximum(np.linalg.norm(vn, axis=1, keepdims=True), 1e-12)
        area = float(0.5 * np.linalg.norm(fr, axis=1).sum())
        print(f"  mesh {raw_tris} -> {len(F_lo)} tris, {area:.0f} m2 ({time.time() - t0:.0f}s)", flush=True)

    g = Glb3(f"build_rock_r3.py {a.variant}")
    fl_alb, fl_nrm, fl_orm, period = make_tile_floor()
    m_floor = g.material("Floor", base_tex=g.texture(fl_alb, "jpg", 88), normal_tex=g.texture(fl_nrm, "png"), normal_scale=1.0,
                         orm_tex=g.texture(fl_orm, "jpg", 88), rough=1.0, metal=0.0)
    X0f, X1f, Z0f, Z1f = -6.5, 7.5, -6.3, 6.9
    fpos = np.array([[X0f, 0, Z0f], [X0f, 0, Z1f], [X1f, 0, Z1f], [X1f, 0, Z0f]], np.float32)
    fuv = np.stack([(fpos[:, 0] - X0f) / period, (fpos[:, 2] - Z0f) / period], 1).astype(np.float32)
    meshes = []
    stats = dict(variant=a.variant, cfg=VARIANTS[a.variant], raw_tris=raw_tris, area_m2=round(area, 1), preview=a.preview)
    if a.preview:
        m_rock = g.material("TheaterRock", base_factor=(0.2, 0.19, 0.18), rough=0.9, metal=0.0)
        meshes.append(("TheaterRock", g.mesh("TheaterRock", V_lo, vn.astype(np.float32), F_lo, m_rock)))
        g.markup = {}
        stats["rock_tris"] = int(len(F_lo))
    else:
        if mesh_in is not None:
            pos, nrm, uv, idx = mesh_in
        else:
            vm, ind, uvs = tiled_unwrap(V_lo, F_lo, a.res, a.workers)
            print(f"  xatlas ({time.time() - t0:.0f}s)", flush=True)
            pos, nrm, uv, idx = V_lo[vm].astype(np.float32), vn[vm].astype(np.float32), uvs.astype(np.float32), ind.astype(np.int32)
        tan = np.zeros((len(pos), 4), np.float32)
        tan[:, 0] = 1
        tan[:, 3] = 1
        rast = rb.rasterize_uv_attributes(pos, nrm, tan, uv, idx, res=a.res)
        mask = rast["mask"]
        yy, xx = np.nonzero(mask)
        P0, N0 = rast["pos"][yy, xx].astype(np.float32), rast["nrm"][yy, xx].astype(np.float32)
        print(f"  bake {a.res}: {len(P0)} texels, {area / len(P0) * 1e6:.1f} mm2/texel ({time.time() - t0:.0f}s)", flush=True)
        nch = a.workers * 6
        chunks = [(P0[c::nch], N0[c::nch]) for c in range(nch)]
        with Pool(a.workers) as pool:
            res = pool.map(_bake_worker, chunks)
        n_hi = np.zeros_like(P0); ao = np.zeros(len(P0), np.float32); curv = np.zeros_like(ao); J = np.zeros_like(ao)
        bi = np.zeros(len(P0), np.int32); hs = np.zeros_like(ao); P1 = np.zeros_like(P0)
        for c, r in enumerate(res):
            n_hi[c::nch], ao[c::nch], curv[c::nch], J[c::nch], bi[c::nch], hs[c::nch], P1[c::nch] = r
        print(f"  bake done ({time.time() - t0:.0f}s)", flush=True)
        # albedo: cool grey rock, per-bed lithology tone, per-slab tone, laminations, darker joints
        s = P1 @ _F.n + 0.12 * _F.w_bed(P1)
        lam = np.sin(s * (2 * np.pi / 0.071) + _F.lam_ph[bi, 1]) * 0.5 + np.sin(s * (2 * np.pi / 0.029) + _F.lam_ph[bi, 2]) * 0.3
        base = np.array([0.150, 0.155, 0.160], np.float32)
        alb = base[None] * _F.bed_rgb[bi] * (0.90 + 0.20 * hs)[:, None] * (1.0 + 0.07 * lam * _F.lam_amp[bi])[:, None] * (1.0 - 0.25 * J)[:, None]
        alb_srgb = np.clip(alb, 0, 1) ** (1 / 2.2)
        rough = np.clip(0.86 + 0.06 * (hs - 0.5) + 0.05 * J, 0.7, 0.97)

        def pack(vals, fill, r=a.res, m=mask, y=yy, x=xx):
            img = np.full((r, r, vals.shape[1]), fill, np.float32)
            img[y, x] = vals
            return np.clip(rb.dilate_uv_image(img, m, radius_px=12) * 255 + 0.5, 0, 255).astype(np.uint8)

        t_alb = g.texture(pack(alb_srgb, 0.4), "jpg", 90)
        t_nrm = g.texture(pack(np.clip(n_hi * 0.5 + 0.5, 0, 1), 0.5), "jpg", 95)
        t_orm = g.texture(pack(np.stack([ao, rough, curv], 1), 0.5), "jpg", 88)
        t_micro = g.texture(make_micro_normal(), kind="jpg", quality=93)
        m_rock = g.material("TheaterRock", base_tex=t_alb, normal_tex=t_nrm, normal_scale=1.0, orm_tex=t_orm, rough=1.0, metal=0.0)
        meshes.append(("TheaterRock", g.mesh("TheaterRock", pos, nrm, idx, m_rock, uv=uv)))
        markup = {"shader": "rock_fracture", "normal_space": "object", "macro_normal_scale": 1.0, "micro_normal_strength": 0.0,
                  "micro_scale": 14.0, "micro_normal": t_micro, "micro_tile": 0.5, "micro_tile_strength": 0.28,
                  "ao_strength": 0.90, "ao_light_affect": 0.70, "edge_sheen": 0.08, "baked_light_strength": 1.0}
        # walls
        lo_b, hi_b = P1.min(0), P1.max(0)
        wall = wall_of(P1, lo_b, hi_b)
        stats.update(rock_tris=int(len(idx)), texel_mm=round(float(np.sqrt(area / len(P0))) * 1000, 2), ao_mean=round(float(ao.mean()), 3),
                     bake_ndot_lt_0_35=round(float((np.sum(n_hi * N0, 1) < 0.35).mean()), 4))
        if not a.no_lichen:
            up = n_hi[:, 1]
            n1 = plane_noise(77, 9, 0.6, 1.8)(P1)
            n2 = plane_noise(78, 9, 2.5, 6.0)(P1)
            tread = smoothstep(0.35, 0.75, up) * (P1[:, 1] > 0.3) * (P1[:, 1] < 3.6)
            raw = 2.4 * (0.62 - ao) + 0.35 * J + 0.30 * tread + 0.35 * n1 + 0.10 * n2 - 0.25 * smoothstep(0.55, 0.8, curv)
            scr = (np.abs(P1[:, 0]) < 3.2) & (P1[:, 1] > 0.2) & (P1[:, 1] < 4.8) & (P1[:, 2] < -4.6)
            raw = np.where(scr | (P1[:, 1] < 0.12), raw - 5.0, raw)
            thr = np.percentile(raw, 100 * (1 - a.lichen))
            gm = np.clip(0.196 + (raw - thr) * 1.1, 0, 1).astype(np.float32)
            covered = gm > 0.196
            stats["lichen_wall_pct"] = {WALLS[k]: round(100 * float(covered[wall == k].mean()), 1) for k in range(5)}
            stats["lichen_total_pct"] = round(100 * float(covered.mean()), 1)
            # the mask at its own (lower) resolution
            rast_m = rb.rasterize_uv_attributes(pos, nrm, tan, uv, idx, res=a.mask_res)
            mm = rast_m["mask"]
            my, mx = np.nonzero(mm)
            from scipy.spatial import cKDTree
            _, nn = cKDTree(P1).query(rast_m["pos"][my, mx].astype(np.float32), k=4, workers=-1)
            gq = gm[nn].mean(1)
            mimg = pack(np.repeat(gq[:, None], 3, 1), 0.0, r=a.mask_res, m=mm, y=my, x=mx)
            t_mask = g.texture(mimg, "png")
            la, le, _ln, lcov = lichen_tile(base=(0.06, 0.07, 0.06))
            # alpha: crust height/density (areolae high, cracks low)
            t_lt = g.texture(la, "png")
            t_le = g.texture(le, "jpg", 92)
            markup.update(lichen_mask=t_mask, lichen_tex=t_lt, lichen_emis=t_le, lichen_tile=1.0, lichen_glow=0.6,
                          lichen_bump=0.0008, lichen_edge_mix=0.6)
            from PIL import Image
            Image.fromarray(mimg[::4, ::4]).save(out / f"lichen_mask_{a.variant}.png")
        g.markup = {"TheaterRock": markup}
    meshes.append(("Floor", g.mesh("Floor", fpos, np.array([[0, 1, 0]] * 4, np.float32), np.array([[0, 1, 2], [0, 2, 3]], np.int32), m_floor, uv=fuv)))
    g.build(meshes, screen_light={"energy": a.energy, "range": 14.0}, ssr=True, ambient=(0.24, 0.24, 0.27), ambient_energy=0.16)
    name = f"theater_r3{a.tag}_{a.variant}{'_preview' if a.preview else ''}"
    total = g.write(out / f"{name}.glb", f"TheaterR3{a.variant}")
    stats.update(glb_mb=round(total / 2**20, 2), seconds=round(time.time() - t0, 1))
    (out / f"{name}.json").write_text(json.dumps(stats, indent=2))
    print(json.dumps(stats, indent=1))


if __name__ == "__main__":
    main()
