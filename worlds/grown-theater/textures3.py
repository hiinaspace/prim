"""Procedural texture sources for grown-theater iteration 3: all patterns are computed here and baked at authoring time.

  swift_hohenberg_3d   3D Swift-Hohenberg pattern formation on a periodic grid (the "geodigital" vein/lamella field for the rock)
  gray_scott_2d        2D Gray-Scott reaction-diffusion on a periodic tile (the "biodigital" skin for the ribs)
  band_noise_3d        periodic band-limited noise tile (fracture-scale microrelief, bedding warp)
  Strata               a 1D stack of beds along the chamber's bedding direction (layer tone, tint, hardness, crystal-bearing flag)
  quasi_field          sum of five plane waves at 72 degrees: a quasiperiodic (five-fold) interference field in the bedding plane
  Solid                world point -> periodic-tile lookup with gradient (trilinear, wrap)

Everything is numpy/scipy; no third-party textures.
"""
import numpy as np
from scipy import ndimage
from scipy import fft as sfft


# ---- 3D Swift-Hohenberg ---------------------------------------------------------------------------------------------------------
def swift_hohenberg_3d(n=128, wavelength_vox=12.0, r=0.35, steps=240, dt=0.6, g=0.0, seed=1, log=print):
    """u_t = r u + g u^2 - u^3 - (k0^2 + lap)^2 u on an n^3 periodic grid, semi-implicit spectral (linear part exact, cubic explicit).
    wavelength_vox is the preferred stripe wavelength in voxels; with g=0 the pattern is lamellar (sheets), with g>0 spots/bcc.
    Returns u scaled to roughly [-1, 1]."""
    rng = np.random.default_rng(seed)
    u = rng.normal(size=(n, n, n)).astype(np.float64) * 0.1
    k1 = 2 * np.pi * sfft.fftfreq(n)
    kz = 2 * np.pi * sfft.rfftfreq(n)
    k2 = k1[:, None, None] ** 2 + k1[None, :, None] ** 2 + kz[None, None, :] ** 2
    k0 = 2 * np.pi / wavelength_vox
    L = r - (k0 * k0 - k2) ** 2 / (k0 ** 4)  # scaled so the unit of u^3 coupling matches k0=1 units
    den = 1.0 - dt * L
    uh = sfft.rfftn(u, workers=-1)
    for i in range(steps):
        u = sfft.irfftn(uh, s=(n, n, n), workers=-1)
        nl = -u ** 3 + g * u ** 2
        uh = (uh + dt * sfft.rfftn(nl, workers=-1)) / den
        if (i + 1) % 80 == 0:
            log(f"    SH step {i + 1}/{steps}: rms {u.std():.3f}")
    u = sfft.irfftn(uh, s=(n, n, n), workers=-1)
    hi = np.percentile(np.abs(u), 99)
    return (u / max(hi, 1e-6)).clip(-1.3, 1.3).astype(np.float32)


# ---- 2D Gray-Scott ---------------------------------------------------------------------------------------------------------------
def gray_scott_2d(n=96, f=0.039, k=0.058, du=0.16, dv=0.08, steps=7000, seed=3, log=print):
    """Gray-Scott on an n x n periodic grid (unit spacing, dt 1); f=0.039,k=0.058 is the maze regime, f=0.0367,k=0.0649 spots.
    Returns v (the activator-like species) normalised to [0, 1]."""
    rng = np.random.default_rng(seed)
    U = np.ones((n, n))
    V = np.zeros((n, n))
    for _ in range(n // 8):
        cx, cy, s = rng.integers(0, n), rng.integers(0, n), rng.integers(3, 7)
        xs = (np.arange(cx - s, cx + s) % n)[:, None]
        ys = (np.arange(cy - s, cy + s) % n)[None, :]
        U[xs, ys] = 0.5
        V[xs, ys] = 0.25
    V += rng.normal(size=(n, n)) * 0.01

    def lap(a):
        return np.roll(a, 1, 0) + np.roll(a, -1, 0) + np.roll(a, 1, 1) + np.roll(a, -1, 1) - 4 * a
    for i in range(steps):
        uvv = U * V * V
        U = U + du * lap(U) - uvv + f * (1 - U)
        V = V + dv * lap(V) + uvv - (f + k) * V
    log(f"    Gray-Scott {n}^2 f={f} k={k}: V range {V.min():.3f}..{V.max():.3f}, std {V.std():.3f}")
    V = (V - V.min()) / max(V.max() - V.min(), 1e-9)
    return V.astype(np.float32)


def upsample_periodic(a, m):
    """Spectral (exact for periodic bandlimited data) upsampling of a square 2D array to m x m."""
    n = a.shape[0]
    F = np.fft.fftshift(np.fft.fft2(a))
    out = np.zeros((m, m), complex)
    o = (m - n) // 2
    out[o:o + n, o:o + n] = F
    return np.real(np.fft.ifft2(np.fft.ifftshift(out))) * (m * m) / (n * n)


# ---- band-limited noise tile -----------------------------------------------------------------------------------------------------
def band_noise_3d(n=128, lo_vox=8.0, hi_vox=40.0, seed=2):
    """Periodic Gaussian noise whose spectrum is a smooth band between wavelengths lo..hi voxels; normalised to unit std."""
    rng = np.random.default_rng(seed)
    w = rng.normal(size=(n, n, n))
    W = sfft.rfftn(w, workers=-1)
    k1 = sfft.fftfreq(n)
    kz = sfft.rfftfreq(n)
    k = np.sqrt(k1[:, None, None] ** 2 + k1[None, :, None] ** 2 + kz[None, None, :] ** 2)
    klo, khi = 1.0 / hi_vox, 1.0 / lo_vox
    g = np.exp(-0.5 * (np.log(np.maximum(k, 1e-6) / np.sqrt(klo * khi)) / 0.55) ** 2)
    g[0, 0, 0] = 0
    a = sfft.irfftn(W * g, s=(n, n, n), workers=-1)
    return (a / a.std()).astype(np.float32)


class Solid:
    """A periodic 3D tile read at world points: value and world-space gradient. The tile has `vox` metres per voxel at scale 1 and the
    lookup frame M (3x3, rows = tile axes expressed in world axes, so tile coords = M p / vox + offset); `scale` multiplies p first."""

    def __init__(self, tile, vox, M=None):
        self.tile = tile.astype(np.float32)
        self.vox = vox
        self.M = np.eye(3) if M is None else np.asarray(M, float)
        gx, gy, gz = np.gradient(self.tile)
        self.grads = [gx, gy, gz]

    def _coords(self, p, scale, off):
        c = (p * scale) @ self.M.T / self.vox + off
        return c.T

    def value(self, p, scale=1.0, off=0.0):
        return ndimage.map_coordinates(self.tile, self._coords(p, scale, off), order=1, mode="grid-wrap")

    def value_grad(self, p, scale=1.0, off=0.0):
        c = self._coords(p, scale, off)
        v = ndimage.map_coordinates(self.tile, c, order=1, mode="grid-wrap")
        gc = np.stack([ndimage.map_coordinates(g, c, order=1, mode="grid-wrap") for g in self.grads], 1)  # per voxel, tile axes
        gw = (gc @ self.M) * (scale / self.vox)  # d/dp = M^T gc * scale / vox
        return v, gw


# ---- strata ----------------------------------------------------------------------------------------------------------------------
class Strata:
    """Beds along a coordinate t (metres along the bedding normal): per-bed tone in [-1,1], tint in [-1,1] (cool..warm), hardness in
    [-1,1] (drives relief), crystal-bearing flag. Tabulated every 2 mm over [-40, 40] m and smoothed over ~1 cm so edges stay crisp but
    not aliased at the atlas's texel size. A few thick 'formation' boundaries carry a larger tone step than the thin laminae."""

    def __init__(self, seed=5, t_lo=-40.0, t_hi=40.0, dt=0.002, median=0.075):
        rng = np.random.default_rng(seed)
        self.t_lo, self.dt = t_lo, dt
        edges = [t_lo]
        while edges[-1] < t_hi:
            edges.append(edges[-1] + float(np.clip(median * np.exp(0.75 * rng.normal()), 0.025, 0.55)))
        edges = np.array(edges)
        nb = len(edges) - 1
        tone = np.zeros(nb)
        tint = np.zeros(nb)
        hard = np.zeros(nb)
        xtal = np.zeros(nb)
        form = 0.0
        for i in range(nb):
            if rng.random() < 0.015:  # formation boundary: the tone jumps
                form = 0.8 * rng.normal()
            tone[i] = np.clip(0.55 * (tone[i - 1] if i else 0) + 0.7 * rng.normal() + 0.5 * form, -1, 1)
            tint[i] = np.clip(0.8 * (tint[i - 1] if i else 0) + 0.45 * rng.normal(), -1, 1)
            hard[i] = np.clip(0.5 * tone[i] + 0.6 * rng.normal(), -1, 1)
            xtal[i] = 1.0 if rng.random() < 0.11 else 0.0
        self.edges = edges
        n = int((t_hi - t_lo) / dt) + 1
        t = t_lo + dt * np.arange(n)
        idx = np.clip(np.searchsorted(edges, t, side="right") - 1, 0, nb - 1)
        sig = 0.01 / dt
        self.tone = ndimage.gaussian_filter1d(tone[idx], sig)
        self.tint = ndimage.gaussian_filter1d(tint[idx], 2 * sig)
        self.hard = ndimage.gaussian_filter1d(hard[idx], sig)
        self.xtal = ndimage.gaussian_filter1d(xtal[idx], 0.5 * sig)
        self.dhard = np.gradient(self.hard, dt)

    def at(self, t):
        x = (np.asarray(t) - self.t_lo) / self.dt
        x = np.clip(x, 0, len(self.tone) - 1.001)
        i = x.astype(int)
        f = x - i
        out = {}
        for k in ("tone", "tint", "hard", "xtal", "dhard"):
            a = getattr(self, k)
            out[k] = a[i] * (1 - f) + a[i + 1] * f
        return out


def quasi_field(a, b, spacing):
    """Five-fold quasiperiodic interference of plane waves in the (a, b) plane (metres), value in [-1, 1]; `spacing` is the wave period."""
    s = 0.0
    for i in range(5):
        th = 2 * np.pi * i / 5
        s = s + np.cos(2 * np.pi / spacing * (a * np.cos(th) + b * np.sin(th)))
    return s / 5.0  # peak 1 at the origin; rms about 0.32
