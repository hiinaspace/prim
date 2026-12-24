#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Field continuity check for the r3 shell variants: sample near-surface points, step 2 mm in a random direction, and count steps
where the field changes sign by more than 1 cm (a jump marching cubes turns into a stair-step; a continuous field with unit slope
changes by at most 2 mm). Also the 99.9th percentile of |df| per 2 mm near the surface, and the solid fraction.

  uv run jumpstat.py [--n 400000] [--cases r3s,r3t,r3t-hard]
"""
import argparse

import numpy as np

import build_rock_r3 as b

KW = {"r3s": {}, "r3t": dict(union=True), "r3t-hard": dict(union=True, hard=True), "r3t-calm": dict(union=True, calm_faces=True)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=400000)
    ap.add_argument("--cases", default="r3s,r3t,r3t-hard")
    a = ap.parse_args()
    for name in a.cases.split(","):
        f = b.StrataShell("b", **KW[name])
        rng = np.random.default_rng(7)
        P = rng.uniform(b.GRID_LO, b.GRID_HI, (a.n * 8, 3)).astype(np.float32)
        f0 = np.concatenate([f.eval(P[k:k + 200000]) for k in range(0, len(P), 200000)])
        solid = float((f0 < 0).mean())
        P, f0 = P[np.abs(f0) < 0.05][:a.n], f0[np.abs(f0) < 0.05][:a.n]
        d = rng.normal(size=P.shape).astype(np.float32)
        d *= 0.002 / np.linalg.norm(d, axis=1, keepdims=True)
        f1 = np.concatenate([f.eval(P[k:k + 200000] + d[k:k + 200000]) for k in range(0, len(P), 200000)])
        df = np.abs(f1 - f0)
        jumps = int(((np.sign(f0) != np.sign(f1)) & (df > 0.01)).sum())
        print(f"{name}: near-surface samples {len(P)}, sign-changing jumps >1 cm per 2 mm step {jumps}, "
              f"|df| p99.9 {np.percentile(df, 99.9) * 1000:.2f} mm, solid fraction {solid:.4f}", flush=True)


if __name__ == "__main__":
    main()
