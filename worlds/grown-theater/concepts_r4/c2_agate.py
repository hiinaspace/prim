"""c2 agate: the lichen mask S liked becomes a set of seeds. A replacement front creeps out of those crevices over the surface (arrival time on a
nearest-neighbour graph of the texels, faster along the bedding, slower over noise-hard rock) and leaves a band each time it stalls: agate.
Band widths follow the Liesegang spacing law (each gap a fixed ratio wider than the last)."""
import numpy as np
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import dijkstra
from scipy.spatial import cKDTree
from common import BED_N, plane_noise, screen_keepout, smoothstep, surface, to_image, pack16

DMAX = 0.40  # metres of front travel the texture can hold


def bands(seed=3, n=2048):
    """1-D colour record of the front, 0..DMAX: rgb (sqrt) and a = glow."""
    rng = np.random.default_rng(seed)
    e = [0.0]
    w = 0.005
    while e[-1] < DMAX:
        e.append(e[-1] + w * rng.uniform(0.6, 1.5)); w = min(w * 1.075, 0.026)
    e = np.array(e)
    pal = np.array([[0.80, 0.78, 0.72], [0.50, 0.60, 0.62], [0.24, 0.33, 0.37], [0.62, 0.40, 0.22], [0.86, 0.74, 0.54], [0.34, 0.20, 0.15], [0.66, 0.72, 0.72]], np.float32)
    k = len(e) - 1
    order = [int(rng.integers(0, 7))]
    for _ in range(k - 1):
        c = int(rng.integers(0, 7))
        order.append(c if c != order[-1] else (c + 2) % 7)
    col = pal[order] * rng.uniform(0.75, 1.1, (k, 1))
    gl = np.where(rng.random(k) < 0.30, rng.uniform(0.4, 1.0, k), 0.0)
    d = (np.arange(n) + 0.5) / n * DMAX
    i = np.clip(np.searchsorted(e, d, side="right") - 1, 0, k - 1)
    f = (d - e[i]) / (e[i + 1] - e[i])
    c = col[i] * (0.82 + 0.25 * f[:, None])     # every band is graded: dense at the stall, clearer behind it
    return np.concatenate([np.sqrt(np.clip(c, 0, 1)), gl[i][:, None]], 1)


def build(g, args):
    s = surface(g, 2048, args.cache)
    P, N, ao = s["P"], s["N"], s["ao"]
    lm = g.image(g.markup["lichen_mask"])[..., 0].astype(np.float32) / 255
    f = lm.shape[0] / 2048
    lv = lm[(s["y"] * f).astype(int), (s["x"] * f).astype(int)]
    keep = screen_keepout(P)
    seedm = (lv > 0.24) & (keep > 0.5) & (P[:, 1] > 0.15)
    # graph on every texel (about 11 mm apart); chart seams join because neighbours are found in space
    Q = P + 0.25 * 0.03 * N
    d, nn = cKDTree(Q).query(Q, k=9, distance_upper_bound=0.05, workers=-1)
    ii = np.repeat(np.arange(len(P)), 8); jj = nn[:, 1:].ravel(); dd = d[:, 1:].ravel()
    ok = np.isfinite(dd) & (jj < len(P))
    ii, jj, dd = ii[ok], jj[ok], dd[ok]
    e = P[jj] - P[ii]
    across = np.abs(e @ BED_N) / np.maximum(dd, 1e-5)
    hard = 1.0 + 0.55 * plane_noise(41, 10, 1.5, 5.0)(P)
    cost = dd * (0.62 + 0.9 * across) * np.clip(0.5 * (hard[ii] + hard[jj]), 0.45, 2.2) * (1 + 2.0 * (np.sum(N[ii] * N[jj], 1) < 0.5))
    G = csr_matrix((np.maximum(cost, 1e-5), (ii, jj)), shape=(len(P), len(P)))
    T, _, src = dijkstra(G, directed=False, indices=np.nonzero(seedm)[0], limit=DMAX, min_only=True, return_predecessors=True)
    T = np.where(np.isfinite(T), T, DMAX)
    # how far each colony got before it ran out: from its seed's own noise, so whole colonies stop together
    reach_n = 0.5 + 0.5 * plane_noise(43, 9, 0.35, 0.9)(P)
    lim = np.clip(0.33 * smoothstep(0.55, 1.25, reach_n), 0.0, 0.36)
    # inside the seeds: continue the bands inward (toward the crevice) as depth into the mask
    inner = np.clip((lv - 0.24) * 0.10, 0, 0.05)
    val = np.where(seedm, 0.05 - inner, 0.05 + T * (DMAX - 0.05) / DMAX)
    lim = np.where(lim > 0.02, lim + 0.05, 0.0)
    cov = lim - val
    print("agate cover pct", 100 * float((cov > 0).mean()))
    hi, lo = pack16(val / DMAX)
    t_v = g.texture(to_image(s, [hi, lo, np.clip((cov / 0.2 + 0.5) * 255, 0, 255).astype(np.uint8)]))
    t_b = g.texture(np.repeat((np.clip(bands()[None], 0, 1) * 255).astype(np.uint8), 4, 0))
    return dict(use_lichen=False, c_front={"tex": t_v, "mips": False}, c_bands={"tex": t_b}, c_glow=0.16)
